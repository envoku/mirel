//! Pointer and keyboard dispatch, focus navigation and hover/activation.
use super::*;

impl Engine {
    /// The modifier keys held from now on (M26.5), which the pointer's
    /// events say.
    pub fn set_modifiers(&mut self, modifiers: Modifiers) {
        self.for_each_frame(&mut |frame| frame.modifiers = modifiers);
        self.modifiers = modifiers;
    }

    /// The pointer moved to `(x, y)` in the page's coordinates, CSS
    /// pixels from the viewport's top left (M26.4, M26.5): the element
    /// there and its ancestors are hovered, with scripts on or off; with
    /// scripts on, the boundary events of the elements left and entered
    /// come first, then `pointermove` and `mousemove`.
    pub fn pointer_move(&mut self, x: f32, y: f32) {
        if self.pick_at(x, y, false) {
            return;
        }
        if self.popup_move(x, y) {
            return;
        }
        // Over a frame (M33.2): its iframe is hovered here, and its
        // document hears the pointer.
        if let Some((node, fx, fy)) = self.pointer_frame(x, y) {
            self.pointer_at(x, y);
            self.with_frame(node, |child| child.pointer_move(fx, fy));
            return;
        }
        // A pointer where it was (the browser's hover kept up after a
        // frame or a scroll) hovers anew, with the boundary events of a
        // change, but did not move: no `pointermove` or `mousemove` (UI
        // Events: those are of the pointer's movement), and no drag.
        let moved = self.pointer != Some((x, y));
        let target = self.pointer_at(x, y).or_else(|| self.held_outside(x, y));
        if !moved {
            return;
        }
        if self.buttons & Button::Primary.bit() != 0 {
            self.drag_in(x, y);
        }
        if let Some(target) = target {
            let event = self.mouse_event("PointerEvent", "pointermove", target, -1, 0, None);
            self.fire(js::Target::Node(scripts::handle(target)), event);
            if !self.shown.no_mouse && self.shown.document.contains(target) {
                let event = self.mouse_event("MouseEvent", "mousemove", target, 0, 0, None);
                self.fire(js::Target::Node(scripts::handle(target)), event);
            }
        }
    }

    /// The pointer left the page: nothing is hovered, and the elements it
    /// was over hear it leave.
    pub fn pointer_leave(&mut self) {
        if let Some(node) = self.shown.pointer_frame.take() {
            self.with_frame(node, Engine::pointer_leave);
        }
        let left = self.shown.hovered.clone();
        self.set_hovered(Vec::new());
        self.boundary(&left, &[]);
        self.pointer = None;
    }

    /// A button went down at `(x, y)` (M26.5), the `count`th press of a
    /// run of quick ones: the element there is active while the primary
    /// one is held, with scripts on or off; with scripts on, `pointerdown`
    /// and, unless it was canceled, `mousedown`.
    pub fn pointer_down(&mut self, x: f32, y: f32, button: Button, count: u32) {
        if self.pick_at(x, y, true) {
            return;
        }
        self.keyboard = false;
        // The user's activation, which lets a script open a tab (M37)
        // and start its sound (M40), and a dialog keep itself open
        // against an Escape (gap batch H).
        let now = self.now();
        frames::lock(&self.frame.tree).activate(now);
        self.shown.scripts.audio_activated();
        self.note_activation();
        // An open list takes the press (M26.8).
        if self.popup_press(x, y) {
            self.buttons |= button.bit();
            return;
        }
        // In a frame (M33.2): the frame takes the focus and the press, and
        // keeps the pointer until the buttons are all up.
        if let Some((node, fx, fy)) = self.pointer_frame(x, y) {
            self.pointer_at(x, y);
            self.buttons |= button.bit();
            self.shown.pressed_frame = Some(node);
            if matches!(button, Button::Primary | Button::Secondary) {
                self.focus_frame(node);
            }
            self.with_frame(node, |child| child.pointer_down(fx, fy, button, count));
            return;
        }
        let target = self.pointer_at(x, y);
        self.buttons |= button.bit();
        self.shown.pressed[button.number() as usize] = target;
        if button == Button::Primary {
            let chain = target
                .map(|node| self.hover_chain(node))
                .unwrap_or_default();
            self.set_flag(ElementState::ACTIVE, chain);
        }
        let Some(target) = target else {
            // Past the root's box: the viewport takes the focus, and the
            // press light dismisses as one on the root would.
            if matches!(button, Button::Primary | Button::Secondary) {
                self.focus(None, false, false);
            }
            if let Some(root) = self.shown.document.document_element() {
                self.light_dismiss(root, false, x, y);
            }
            return;
        };
        let event = self.mouse_event(
            "PointerEvent",
            "pointerdown",
            target,
            button.number(),
            0,
            None,
        );
        if self.fire(js::Target::Node(scripts::handle(target)), event) == Some(true) {
            self.shown.no_mouse = true;
        }
        // The press's light dismiss, canceled or not (gap batch H).
        if self.shown.document.contains(target) {
            self.light_dismiss(target, false, x, y);
        }
        let mut canceled = None;
        if !self.shown.no_mouse && self.shown.document.contains(target) {
            let event = self.mouse_event(
                "MouseEvent",
                "mousedown",
                target,
                button.number(),
                count,
                None,
            );
            canceled = self.fire(js::Target::Node(scripts::handle(target)), event);
        }
        // A media element's controls (M40) take a primary press on them.
        if canceled != Some(true) && button == Button::Primary {
            self.press_media_controls(target, x, y);
        }
        // mousedown's default action (HTML section 6.6.4): the nearest
        // focusable area around the target takes the focus, a text
        // control's shown; with none, the viewport takes it.
        if canceled != Some(true)
            && matches!(button, Button::Primary | Button::Secondary)
            && self.shown.document.contains(target)
        {
            self.cached_styles();
            let styles = self.shown.styled.as_ref().map(|styled| &styled.styles);
            let area = focus::click_focus_target(&self.shown.document, styles, target);
            let visible =
                area.is_some_and(|area| dom::forms::is_text_control(&self.shown.document, area));
            // The press is the sequential focus navigation starting point
            // (HTML section 6.6.3), unless the focus moves, which makes
            // the element focused it.
            self.shown.document.set_starting_point(target);
            self.focus(area, visible, false);
            if button == Button::Primary
                && let Some(area) = area
                && self.text_control() == Some(area)
            {
                self.press_in(area, x, y, count);
            }
            if button == Button::Primary
                && let Some(area) = area
                && self.shown.document.focused() == Some(area)
                && self.shown.document.tag(area) == Some("select")
                && !dom::forms::actually_disabled(&self.shown.document, area)
            {
                if dom::forms::is_list_box(&self.shown.document, area) {
                    let option = std::iter::once(target)
                        .chain(self.shown.document.ancestors(target))
                        .find(|&n| self.shown.document.tag(n) == Some("option"));
                    if let Some(option) = option {
                        self.press_option(area, option);
                    }
                } else {
                    self.open_popup(area, true);
                }
            }
        }
    }

    /// The element focused in the document shown, if any (M26.6).
    pub fn focused(&self) -> Option<NodeId> {
        self.shown.document.focused()
    }

    /// HTML's focusing steps (section 6.6.4) for `area`, or its
    /// unfocusing steps for none (M26.6): the element focused loses it,
    /// with `blur` and `focusout` naming the new one, then `area` gains
    /// it, with `focus` and `focusin` naming the old, shown when
    /// `visible`, and scrolled into view when `scroll`. Nothing when it
    /// has the focus already; a listener that moves the focus meanwhile
    /// has the last word.
    pub(super) fn focus(&mut self, area: Option<NodeId>, visible: bool, scroll: bool) {
        let old = self.shown.document.focused();
        if old == area {
            return;
        }
        // A frame the focus leaves loses it (M33.2): its window hears
        // `blur`.
        if let Some(old) = old {
            self.with_frame(old, |child| child.set_window_focus(false));
        }
        if let Some(old) = old {
            if self.popup_open() == Some(old) {
                self.close_popup();
            }
            self.commit_change(old);
            if self.shown.document.focused() != Some(old) {
                return;
            }
            // The ancestors the two share keep `:focus-within` meanwhile
            // (M26.11).
            match area {
                Some(area) => self.shown.document.blur_toward(area),
                None => self.shown.document.set_focus(None, false),
            }
            self.state_changed();
            for (kind, bubbles) in [("blur", false), ("focusout", true)] {
                if self.shown.document.contains(old) {
                    let event = focus_event(kind, bubbles, area);
                    self.fire(js::Target::Node(scripts::handle(old)), event);
                }
            }
        }
        if self.shown.document.focused().is_some() {
            return;
        }
        let Some(area) = area.filter(|&area| self.shown.document.contains(area)) else {
            self.shown.document.set_focus(None, false);
            self.state_changed();
            return;
        };
        self.shown.document.set_focus(Some(area), visible);
        self.state_changed();
        if scroll {
            self.scroll_focus_into_view(area);
        }
        for (kind, bubbles) in [("focus", false), ("focusin", true)] {
            if self.shown.document.contains(area) {
                let event = focus_event(kind, bubbles, old);
                self.fire(js::Target::Node(scripts::handle(area)), event);
            }
        }
        // A frame the focus enters gains it (M33.2): its window hears
        // `focus`, with the window's own.
        let focused = self.window_focused;
        if self.shown.document.focused() == Some(area) {
            self.with_frame(area, |child| child.set_window_focus(focused));
        }
        self.interest_changed();
    }

    /// Scrolls an element given the focus into view (M26.6), as the
    /// reference browser's focus does: where it does not show whole
    /// ([`Reveal::IfNeeded`]).
    pub(super) fn scroll_focus_into_view(&mut self, node: NodeId) {
        // The `content-visibility: auto` elements around it are relevant
        // to the user now (CSS Containment 2 section 4.3), its box drawn
        // to be scrolled to (gap batch H).
        self.relevant_around(node);
        self.reveal(node, Reveal::IfNeeded);
    }

    /// A text control's edit committed (HTML section 4.10.5.5): `change`
    /// at it when the user changed its value since it took the focus.
    pub(crate) fn commit_change(&mut self, control: NodeId) {
        if dom::forms::commit_edit(&mut self.shown.document, control) {
            // The user's change committed: `:user-invalid` may show
            // (M26.9b).
            let _ = dom::validity::set_user_validity(&mut self.shown.document, control, true);
            self.state_changed();
            let event =
                js::EventInit::new("Event", "change").with("bubbles", js::Field::Bool(true));
            self.fire(js::Target::Node(scripts::handle(control)), event);
        }
    }

    /// The document's state changes are taken, restyling what they reach.
    pub(super) fn state_changed(&mut self) {
        let changes = self.shown.document.take_changes();
        if !changes.is_empty() {
            self.document_changed(changes);
        }
    }

    /// Moves the focus to the next area of the sequential focus order
    /// (HTML section 6.6.3), or the previous for `backward`: Tab and
    /// Shift+Tab. From nothing focused, the first or the last. Past the
    /// end, the page gives up the focus, and the answer is false: the
    /// browser's own interface is to take it.
    pub fn focus_next(&mut self, backward: bool) -> bool {
        self.keyboard = true;
        // In a frame (M33.2): its next area, or past its last the next
        // here.
        if let Some(node) = self.focused_frame() {
            if self
                .with_frame(node, |child| child.focus_next(backward))
                .unwrap_or(false)
            {
                return true;
            }
            return self.focus_after_frame(node, backward);
        }
        let current = self.shown.document.focused();
        self.focus_from(current, backward)
    }

    /// Moves the focus from `current` to the next area of the sequential
    /// order, or the previous for `backward`: an `iframe` with a frame
    /// passed to the frame's first or last area (M33.2), or passed over
    /// when it has none. Past the end, the page gives up the focus. With
    /// nothing focused, or the sequential focus navigation starting point
    /// in the element focused (HTML section 6.6.3, gap batch H), Tab goes
    /// from the starting point; and focusgroups make each of their
    /// segments one stop (gap batch H).
    pub(super) fn focus_from(&mut self, current: Option<NodeId>, backward: bool) -> bool {
        self.cached_styles();
        // As laid out now: which scrollers can scroll, and where reading
        // flows' items are (gap batch H).
        let (width, _) = self.viewport;
        if width > 0 {
            self.layout(width as f32);
        }
        let laid = self
            .shown
            .layout
            .as_ref()
            .map(|cached| focus::Laid::of(&cached.layout));
        let document = &self.shown.document;
        let styles = self.shown.styled.as_ref().map(|styled| &styled.styles);
        let order = focus::sequential_order(document, styles, laid.as_ref());
        let context = focus_group::Context {
            document,
            styles,
            laid: laid.as_ref(),
        };
        let current = current.filter(|&c| document.contains(c));
        // The starting point, when it is not the element focused but in
        // it, or when nothing is.
        let start = document
            .starting_point()
            .filter(|&start| match (start, current) {
                (_, None) => true,
                (dom::StartingPoint::Node(node), Some(current)) => {
                    node != current
                        && document.is_shadow_including_inclusive_ancestor(current, node)
                }
                (dom::StartingPoint::Point { .. }, Some(_)) => false,
            });
        let stops = focus_group::TabStops::new(&context, &order, current);
        let mut from = current;
        let mut origin = match (current, start) {
            (_, Some(start)) => {
                let beside =
                    focus::navigate_from_start(document, styles, laid.as_ref(), start, backward);
                if let dom::StartingPoint::Node(node) = start {
                    from = Some(node);
                }
                Self::beside(&order, beside)
            }
            (Some(current), None) => match order.iter().position(|&node| node == current) {
                Some(at) => focus_group::Origin::At(at),
                // An element focused that is not in the order (a negative
                // `tabindex`, or in a scope skipped so, D68) is left for
                // the area after it in its scope, or the scopes around it.
                None => {
                    let beside =
                        focus::navigate_from(document, styles, laid.as_ref(), current, backward);
                    Self::beside(&order, beside)
                }
            },
            (None, None) => focus_group::Origin::Nothing,
        };
        loop {
            let context = focus_group::Context {
                document: &self.shown.document,
                styles: self.shown.styled.as_ref().map(|styled| &styled.styles),
                laid: laid.as_ref(),
            };
            let next = match &stops {
                Some(stops) => stops.next(&context, &order, from, origin, backward),
                None => match (origin, backward) {
                    (focus_group::Origin::At(i), false) => order.get(i + 1).copied(),
                    (focus_group::Origin::At(i), true) => i.checked_sub(1).map(|i| order[i]),
                    (focus_group::Origin::Beside(j), _) => order.get(j).copied(),
                    (focus_group::Origin::Nothing, false) => order.first().copied(),
                    (focus_group::Origin::Nothing, true) => order.last().copied(),
                    (focus_group::Origin::Direct(node), _) => Some(node),
                    (focus_group::Origin::Past, _) => None,
                },
            };
            let Some(next) = next else {
                // Past the end the page gives up the focus, and the next
                // Tab into it starts from its edge.
                self.focus(None, false, false);
                self.shown.document.clear_starting_point();
                return false;
            };
            if self.shown.frames.contains_key(&next) {
                let entered = self
                    .with_frame(next, |child| {
                        child.focus(None, false, false);
                        child.focus_next(backward)
                    })
                    .unwrap_or(false);
                if entered {
                    self.focus_frame(next);
                    return true;
                }
                // Passed over: on from it.
                from = Some(next);
                origin = match order.iter().position(|&node| node == next) {
                    Some(at) => focus_group::Origin::At(at),
                    None => {
                        self.focus(None, false, false);
                        return false;
                    }
                };
                continue;
            }
            return self.focus_area(next);
        }
    }

    /// Where Tab goes on from in the sequential order `order` when it
    /// starts beside it: at the area `beside` plain navigation found, that
    /// area itself when the order does not have it (one in a scope a
    /// `tabindex` keeps out), or past the end when it found none.
    pub(super) fn beside(order: &[NodeId], beside: Option<NodeId>) -> focus_group::Origin {
        match beside {
            Some(b) => match order.iter().position(|&node| node == b) {
                Some(at) => focus_group::Origin::Beside(at),
                None => focus_group::Origin::Direct(b),
            },
            None => focus_group::Origin::Past,
        }
    }

    /// Gives `next`, an area Tab reached, the focus.
    pub(super) fn focus_area(&mut self, next: NodeId) -> bool {
        self.focus(Some(next), true, true);
        // A text field Tab reaches has its text selected, as in the
        // reference browser (M26.8).
        if self.text_control() == Some(next) && self.shown.document.tag(next) == Some("input") {
            self.move_in(next, text::edit::Command::SelectAll);
        }
        true
    }

    /// Whether the window has the system's focus (M26.6): when it loses it,
    /// the element focused hears `blur`, then the window; when it comes
    /// back, the window hears `focus`, then the element.
    pub fn set_window_focus(&mut self, focused: bool) {
        if self.window_focused == focused {
            return;
        }
        self.window_focused = focused;
        self.close_popup();
        // With the focus in a frame (M33.2), its window hears it alone.
        if let Some(node) = self.focused_frame() {
            self.with_frame(node, |child| child.set_window_focus(focused));
            return;
        }
        let element = self.shown.document.focused();
        let kind = if focused { "focus" } else { "blur" };
        let at_element = |engine: &mut Engine| {
            if let Some(element) = element {
                let event = focus_event(kind, false, None);
                engine.fire(js::Target::Node(scripts::handle(element)), event);
            }
        };
        if !focused {
            at_element(self);
        }
        self.fire(js::Target::Window, focus_event(kind, false, None));
        if focused {
            at_element(self);
        }
    }

    /// A key went down (M26.6): `keydown` at the element focused, or the
    /// body; then, unless a listener canceled it, its default action: Tab
    /// moves the focus, Enter activates a link or a button, Space arms a
    /// button for its release, and the scrolling keys scroll the page when
    /// no text control has the focus.
    pub fn key_down(&mut self, key: &Key) -> KeyOutcome {
        self.keyboard = true;
        // Escape activates nothing, as the reference has it (HTML's
        // activation-triggering input event: a `keydown` but Escape's).
        if key.key != "Escape" {
            self.note_activation();
            let now = self.now();
            frames::lock(&self.frame.tree).activate(now);
            self.shown.scripts.audio_activated();
        }
        if self.shown.popup.is_some() {
            return self.popup_key(key);
        }
        // The frame focused takes it (M33.2); Tab past its last area goes
        // on here.
        if let Some(node) = self.focused_frame() {
            let outcome = self.with_frame(node, |child| child.key_down(key));
            match outcome {
                Some(KeyOutcome::FocusLeft) => {
                    return if self.focus_after_frame(node, self.modifiers.shift) {
                        KeyOutcome::Taken
                    } else {
                        KeyOutcome::FocusLeft
                    };
                }
                Some(outcome) => return outcome,
                None => {}
            }
        }
        if let Some(target) = self.key_target() {
            let event = self.key_event("keydown", key, None);
            if self.fire(js::Target::Node(scripts::handle(target)), event) == Some(true) {
                return KeyOutcome::Taken;
            }
        }
        let outcome = self.key_default(key);
        let pressed = self.key_press(key);
        // A key that types does so after its `keypress` (M26.8), the
        // control it types in brought into view, as the reference
        // browser brings its caret.
        if pressed
            && outcome == KeyOutcome::Ignored
            && let Some(control) = self.text_control()
            && self.type_key(control, key)
        {
            self.reveal(control, Reveal::IfNeeded);
            return KeyOutcome::Taken;
        }
        outcome
    }

    /// A key's default action, after its `keydown` (M26.6).
    pub(super) fn key_default(&mut self, key: &Key) -> KeyOutcome {
        if key.key != "Tab"
            && let Some(control) = self.text_control()
            && let Some(outcome) = self.edit_key(control, key)
        {
            return outcome;
        }
        if key.key != "Tab"
            && let Some(select) = self.shown.document.focused().filter(|&node| {
                self.shown.document.tag(node) == Some("select")
                    && !dom::forms::actually_disabled(&self.shown.document, node)
            })
            && let Some(outcome) = self.select_key(select, key)
        {
            return outcome;
        }
        let m = self.modifiers;
        let plain = !m.ctrl && !m.alt && !m.meta;
        // A media key (M40 step 8): the session's action, or its default.
        if key.key.starts_with("Media") {
            let shown = &mut self.shown;
            if shown
                .scripts
                .media_key(&key.key, &shown.document, &shown.page, &mut self.network)
            {
                self.changed = true;
                return KeyOutcome::Taken;
            }
        }
        // A focused media element's controls (M40): the space plays or
        // pauses, the arrows skip five seconds.
        if plain
            && let Some(media) = self.shown.document.focused().filter(|&node| {
                matches!(self.shown.document.tag(node), Some("video" | "audio"))
                    && self.shown.document.attr(node, "controls").is_some()
            })
        {
            let action = match key.key.as_str() {
                " " => Some(playback::Control::Play),
                "ArrowLeft" => Some(playback::Control::Skip(-5.0)),
                "ArrowRight" => Some(playback::Control::Skip(5.0)),
                _ => None,
            };
            if let Some(action) = action {
                let shown = &mut self.shown;
                shown.scripts.media_control(
                    media,
                    action,
                    &shown.document,
                    &shown.page,
                    &mut self.network,
                );
                self.changed = true;
                return KeyOutcome::Taken;
            }
        }
        // An Escape is the user's close request (HTML section 6.13.2, gap
        // batch H): the topmost dialog or popover closes.
        if key.key == "Escape" && plain && self.close_request() {
            return KeyOutcome::Taken;
        }
        // The arrow keys in a radio group, then in a focusgroup (gap batch
        // H).
        if plain && !m.shift {
            if let Some(outcome) = self.radio_key(key) {
                return outcome;
            }
            if let Some(outcome) = self.focus_group_key(key) {
                return outcome;
            }
        }
        let scrolls = self.viewport_takes_user_scrolls();
        let focused = self.shown.document.focused();
        // The keys scroll around the focus, or with none around HTML's
        // sequential focus navigation starting point, where a press left it.
        let origin = focused.or(match self.shown.document.starting_point() {
            Some(dom::StartingPoint::Node(node)) => Some(node),
            _ => None,
        });
        let document = &self.shown.document;
        let text_control = focused.is_some_and(|node| dom::forms::is_text_control(document, node));
        let clicks = |space| focused.filter(|&node| key_clicks(document, node, space));
        match key.key.as_str() {
            "Tab" if plain => {
                if self.focus_next(m.shift) {
                    KeyOutcome::Taken
                } else {
                    KeyOutcome::FocusLeft
                }
            }
            "Enter" if plain && clicks(false).is_some() => {
                if let Some(element) = clicks(false) {
                    self.key_click(element);
                }
                KeyOutcome::Taken
            }
            " " if plain && clicks(true).is_some() => {
                self.shown.space = clicks(true);
                KeyOutcome::Taken
            }
            _ if text_control => KeyOutcome::Ignored,
            "ArrowLeft" | "ArrowRight" if plain => {
                let way = if key.key == "ArrowLeft" { -1.0 } else { 1.0 };
                match self.key_scroller(origin, 0, way) {
                    Some(node) => self.scroll_element_across_by(node, way * SCROLL_STEP),
                    None if scrolls => self.scroll_across_by(way * SCROLL_STEP),
                    None => return KeyOutcome::Ignored,
                }
                KeyOutcome::Taken
            }
            "ArrowDown" | "ArrowUp" | "PageDown" | "PageUp" | " " | "Home" | "End"
                if plain || m.shift =>
            {
                let way = match key.key.as_str() {
                    "ArrowUp" | "PageUp" | "Home" => -1.0,
                    " " if m.shift => -1.0,
                    _ => 1.0,
                };
                match self.key_scroller(origin, 1, way) {
                    // A scroll container around the focus takes it (CSSOM
                    // View section 13's keyboard scrolling, as the
                    // reference browser scrolls), a page being seven
                    // eighths of its height less its scroll padding.
                    Some(node) => {
                        let page = self.element_page_step(node);
                        match key.key.as_str() {
                            "ArrowDown" | "ArrowUp" => {
                                self.scroll_element_by(node, way * SCROLL_STEP);
                            }
                            "Home" | "End" => {
                                let before = self.scroll_targets(Some(node));
                                let to = if way < 0.0 { 0.0 } else { f32::INFINITY };
                                self.scroll_element_to(node, to);
                                self.note_scroll(Some(node), before, false);
                            }
                            _ => {
                                self.scroll_element_by(node, way * page.max(SCROLL_STEP));
                                self.snap_way(Some(node), 3);
                            }
                        }
                    }
                    None if scrolls => {
                        let page = self.page_step();
                        match key.key.as_str() {
                            "ArrowDown" | "ArrowUp" => self.scroll_by(way * SCROLL_STEP),
                            "Home" | "End" => {
                                let before = self.scroll_targets(None);
                                self.scroll_to(if way < 0.0 { 0.0 } else { f32::INFINITY });
                                self.note_scroll(None, before, false);
                            }
                            _ => {
                                self.scroll_by(way * page);
                                self.snap_way(None, 3);
                            }
                        }
                    }
                    None => return KeyOutcome::Ignored,
                }
                KeyOutcome::Taken
            }
            _ => KeyOutcome::Ignored,
        }
    }

    /// The scroll container a key scrolls in `axis` (0 across, 1 down),
    /// `way` its direction: the `focused` element (or the node of the
    /// sequential focus navigation starting point), or the nearest element
    /// around it in the flat tree, that the user can scroll in that axis
    /// (`overflow` `auto` or `scroll` there) and that can still move that
    /// way, as the reference browser picks it; `None` for the viewport.
    pub(super) fn key_scroller(
        &mut self,
        focused: Option<NodeId>,
        axis: usize,
        way: f32,
    ) -> Option<NodeId> {
        let focused = focused?;
        let document = &self.shown.document;
        let around: Vec<NodeId> = std::iter::once(focused)
            .chain(document.flat_ancestors(focused))
            .filter(|&node| document.is_element(node))
            .collect();
        let width = self.viewport.0 as f32;
        if width == 0.0 {
            return None;
        }
        let layout = self.layout(width);
        let scrollers: Vec<NodeId> = around
            .into_iter()
            .filter(|&node| {
                fragment_of(&layout.roots, node).is_some_and(|f| {
                    let overflow = if axis == 0 {
                        f.style.overflow_x
                    } else {
                        f.style.overflow_y
                    };
                    !f.style.root
                        && f.clips()
                        && matches!(overflow, Overflow::Auto | Overflow::Scroll)
                })
            })
            .collect();
        scrollers.into_iter().find(|&node| {
            let target = self.scroll_targets(Some(node));
            let (min, max) = if axis == 0 {
                self.element_scroll_range_x(node)
            } else {
                (0.0, self.element_max_scroll(node))
            };
            let at = [target.0, target.1][axis];
            (way > 0.0 && at < max) || (way < 0.0 && at > min)
        })
    }

    /// A page's scroll of a scroll container by a key: seven eighths of
    /// the height of its padding box, its scrollport's, as laid out, less
    /// its `scroll-padding` above and below, which a page leaves out (CSS
    /// Scroll Snap 1 section 4.1), as the reference browser's does; 0 for
    /// one with no box.
    pub(super) fn element_page_step(&mut self, node: NodeId) -> f32 {
        let width = self.viewport.0 as f32;
        if width == 0.0 {
            return 0.0;
        }
        fragment_of(&self.layout(width).roots, node).map_or(0.0, |f| {
            let [top, right, bottom, left] = f.style.used_border_width();
            let port = ((f.w - left - right).max(0.0), (f.h - top - bottom).max(0.0));
            let [above, _, below, _] = scroll_snap::scroll_padding(&f.style, port);
            port.1 * 0.875 - above - below
        })
    }

    /// An arrow key at a radio button focused (HTML leaves it to the user
    /// agent): the next radio button of its group that can take the
    /// focus, or the previous for Left and Up (Right and Left swapped
    /// right to left), round to the first, is focused and clicked, which
    /// checks it, as the reference browser does. `None` for another key
    /// or element.
    pub(super) fn radio_key(&mut self, key: &Key) -> Option<KeyOutcome> {
        let document = &self.shown.document;
        let radio = document.focused().filter(|&node| {
            document.tag(node) == Some("input") && dom::forms::input_type(document, node) == "radio"
        })?;
        let rtl = self
            .shown
            .styled
            .as_ref()
            .and_then(|styled| styled.styles.get(radio))
            .is_some_and(|style| style.direction == style::computed::Direction::Rtl);
        let forward = match key.key.as_str() {
            "ArrowDown" => true,
            "ArrowUp" => false,
            "ArrowRight" => !rtl,
            "ArrowLeft" => rtl,
            _ => return None,
        };
        self.cached_styles();
        let document = &self.shown.document;
        let styles = self.shown.styled.as_ref().map(|styled| &styled.styles);
        let group = dom::forms::radio_group(document, radio);
        let at = group.iter().position(|&node| node == radio)?;
        let n = group.len();
        let next = (1..n)
            .map(|step| match forward {
                true => group[(at + step) % n],
                false => group[(at + n - step) % n],
            })
            .find(|&node| focus::focusable(document, styles, node))?;
        self.focus(Some(next), true, true);
        self.key_click(next);
        Some(KeyOutcome::Taken)
    }

    /// An arrow key, Home or End in a focusgroup (gap batch H): the focus
    /// moves to the item it says, if any. `None` when the focusgroup does
    /// not take the key there.
    pub(super) fn focus_group_key(&mut self, key: &Key) -> Option<KeyOutcome> {
        let focused = self.shown.document.focused()?;
        self.shown.document.focus_group_owner(focused)?;
        self.cached_styles();
        let (width, _) = self.viewport;
        if width > 0 {
            self.layout(width as f32);
        }
        let laid = self
            .shown
            .layout
            .as_ref()
            .map(|cached| focus::Laid::of(&cached.layout));
        let context = focus_group::Context {
            document: &self.shown.document,
            styles: self.shown.styled.as_ref().map(|styled| &styled.styles),
            laid: laid.as_ref(),
        };
        let target = context.directional_target(focused, &key.key)?;
        if let Some(target) = target {
            self.focus(Some(target), true, true);
        }
        Some(KeyOutcome::Taken)
    }

    /// A page's scroll by a key: the viewport's height less a line, so a
    /// line of context stays.
    pub(super) fn page_step(&self) -> f32 {
        (self.viewport.1 as f32 - SCROLL_STEP).max(SCROLL_STEP)
    }

    /// The `keypress` for each character a key types (UI Events section
    /// 5.6.4, the reference browser's legacy event): none for a control
    /// character but Enter's, nor with Ctrl or Meta held but as AltGr;
    /// its `charCode` and `keyCode` the character's.
    /// Whether no `keypress` was canceled, and so the key may type.
    pub(super) fn key_press(&mut self, key: &Key) -> bool {
        let m = self.modifiers;
        if (m.ctrl && !m.alt) || m.meta {
            return true;
        }
        let Some(text) = key.text.clone() else {
            return true;
        };
        let mut typed = true;
        for c in text.chars() {
            if c.is_control() && c != '\r' {
                continue;
            }
            let Some(target) = self.key_target() else {
                return typed;
            };
            let press = Key {
                key: if c == '\r' {
                    "Enter".to_owned()
                } else {
                    c.to_string()
                },
                text: None,
                ..key.clone()
            };
            let event = self.key_event("keypress", &press, Some(c as u32));
            if self.fire(js::Target::Node(scripts::handle(target)), event) == Some(true) {
                typed = false;
            }
        }
        typed
    }

    /// A key came up (M26.6): `keyup`; Space's release clicks the button
    /// its press armed.
    pub fn key_up(&mut self, key: &Key) {
        if let Some(node) = self.focused_frame()
            && self.with_frame(node, |child| child.key_up(key)).is_some()
        {
            return;
        }
        if let Some(target) = self.key_target() {
            let event = self.key_event("keyup", key, None);
            self.fire(js::Target::Node(scripts::handle(target)), event);
        }
        if key.key == " "
            && let Some(armed) = self.shown.space.take()
            && self.shown.document.focused() == Some(armed)
        {
            self.key_click(armed);
        }
    }

    /// Where a key's events go: the element focused, or the body, or the
    /// document's element.
    pub(super) fn key_target(&self) -> Option<NodeId> {
        let document = &self.shown.document;
        document.focused().or_else(|| {
            let html = document.element_children(document.root()).next()?;
            document
                .element_children(html)
                .find(|&child| matches!(document.tag(child), Some("body" | "frameset")))
                .or(Some(html))
        })
    }

    /// A `KeyboardEvent` of `kind` for `key` (UI Events section 5.6):
    /// bubbling, cancelable and composed, its legacy `keyCode` the
    /// reference browser's, or for a `keypress` its `charCode`'s.
    pub(super) fn key_event(&self, kind: &str, key: &Key, char_code: Option<u32>) -> js::EventInit {
        use js::Field::{Bool, Number, String as Text, Window};
        let m = self.modifiers;
        let key_code = char_code.unwrap_or_else(|| keys::key_code(key));
        js::EventInit::new("KeyboardEvent", kind)
            .with("bubbles", Bool(true))
            .with("cancelable", Bool(true))
            .with("composed", Bool(true))
            .with("view", Window)
            .with("key", Text(key.key.clone()))
            .with("code", Text(key.code.clone()))
            .with("location", Number(f64::from(key.location)))
            .with("repeat", Bool(key.repeat))
            .with("keyCode", Number(f64::from(key_code)))
            .with("charCode", Number(f64::from(char_code.unwrap_or(0))))
            .with("shiftKey", Bool(m.shift))
            .with("ctrlKey", Bool(m.ctrl))
            .with("altKey", Bool(m.alt))
            .with("metaKey", Bool(m.meta))
    }

    /// The click a key gives an element (Enter on a link or a button,
    /// Space's release on a button): a trusted `click`, at no point, its
    /// detail 0, as the reference browser's; with no listener, the
    /// activation behaviour itself.
    pub(super) fn key_click(&mut self, element: NodeId) {
        let event = js::EventInit::new("PointerEvent", "click")
            .with("bubbles", js::Field::Bool(true))
            .with("cancelable", js::Field::Bool(true))
            .with("composed", js::Field::Bool(true))
            .with("view", js::Field::Window)
            .with("pointerId", js::Field::Number(-1.0));
        if self
            .fire(js::Target::Node(scripts::handle(element)), event)
            .is_none()
        {
            self.activate(element);
        }
    }

    /// A button came up at `(x, y)` (M26.5): `pointerup` and `mouseup`;
    /// then, at the nearest element over both the press and the release,
    /// `click` for the primary button, its activation behaviour run unless
    /// it was canceled (a link is followed), and `dblclick` after a second
    /// press; `auxclick` for another, and `contextmenu` after it for the
    /// secondary one. With scripts off, the activation alone.
    pub fn pointer_up(&mut self, x: f32, y: f32, button: Button, count: u32) {
        if self.picked_release() {
            return;
        }
        // A press a frame took (M33.2) comes up in it, wherever.
        if self.shown.pressed_frame.is_some()
            && let Some((node, fx, fy)) = self.pointer_frame(x, y)
        {
            self.pointer_at(x, y);
            self.buttons &= !button.bit();
            if self.buttons == 0 {
                self.shown.pressed_frame = None;
            }
            self.with_frame(node, |child| child.pointer_up(fx, fy, button, count));
            return;
        }
        let target = self.pointer_at(x, y).or_else(|| self.held_outside(x, y));
        self.buttons &= !button.bit();
        let pressed = self.shown.pressed[button.number() as usize].take();
        if button == Button::Primary {
            self.set_flag(ElementState::ACTIVE, Vec::new());
            self.shown.selecting = None;
        }
        let no_mouse = self.shown.no_mouse;
        if self.buttons == 0 {
            self.shown.no_mouse = false;
        }
        if button == Button::Primary && self.popup_release(x, y) {
            return;
        }
        let Some(target) = target else {
            if button == Button::Primary
                && let Some(root) = self.shown.document.document_element()
            {
                self.light_dismiss(root, true, x, y);
            }
            return;
        };
        let event = self.mouse_event(
            "PointerEvent",
            "pointerup",
            target,
            button.number(),
            0,
            None,
        );
        self.fire(js::Target::Node(scripts::handle(target)), event);
        if !no_mouse && self.shown.document.contains(target) {
            let event = self.mouse_event(
                "MouseEvent",
                "mouseup",
                target,
                button.number(),
                count,
                None,
            );
            self.fire(js::Target::Node(scripts::handle(target)), event);
        }
        // The release's light dismiss, after its `mouseup` and before the
        // click, as the reference browser orders them.
        if button == Button::Primary && self.shown.document.contains(target) {
            self.light_dismiss(target, true, x, y);
        }
        let Some(clicked) = pressed.and_then(|pressed| self.common_ancestor(pressed, target))
        else {
            return;
        };
        let at = js::Target::Node(scripts::handle(clicked));
        match button {
            Button::Primary => {
                let event = self.mouse_event("PointerEvent", "click", clicked, 0, count, None);
                if self.fire(at, event).is_none() {
                    // Nothing listens: the activation behaviour, as the
                    // dispatch would run it.
                    self.activate(clicked);
                }
                if count == 2 && self.shown.document.contains(clicked) {
                    let event = self.mouse_event("MouseEvent", "dblclick", clicked, 0, 2, None);
                    self.fire(at, event);
                }
            }
            Button::Auxiliary | Button::Secondary => {
                let event = self.mouse_event(
                    "PointerEvent",
                    "auxclick",
                    clicked,
                    button.number(),
                    count,
                    None,
                );
                let canceled = self.fire(at, event) == Some(true);
                // A link clicked with the middle button opens in a new
                // tab, behind this one, or shown with Shift (M37).
                if button == Button::Auxiliary
                    && !canceled
                    && let Some(link) = self.link_around(clicked)
                    && let Some(url) = self.link_url(&link)
                {
                    let show = self.modifiers.shift;
                    self.open_tab(url, show, false);
                }
                if button == Button::Secondary && self.shown.document.contains(clicked) {
                    let event =
                        self.mouse_event("PointerEvent", "contextmenu", clicked, 2, 0, None);
                    self.fire(at, event);
                }
            }
            Button::Back | Button::Forward => {}
        }
    }

    /// Where the events of a press held past the viewport go, the point
    /// `(x, y)` outside it: the document's element, as the reference
    /// browser keeps a frame's pointer while a press that began in it is
    /// held (M33.2).
    pub(super) fn held_outside(&self, x: f32, y: f32) -> Option<NodeId> {
        let (w, h) = self.viewport;
        let outside = x < 0.0 || y < 0.0 || x >= w as f32 || y >= h as f32;
        if self.buttons == 0 || !outside {
            return None;
        }
        self.shown.document.document_element()
    }

    /// The element under `(x, y)`, the pointer moved there: the hovered
    /// elements are those under it now, and, with scripts on, the
    /// elements left and entered hear it (UI Events section 4.3.4,
    /// Pointer Events section 4.1, in the reference browser's order).
    pub(super) fn pointer_at(&mut self, x: f32, y: f32) -> Option<NodeId> {
        self.pointer = Some((x, y));
        let before = self.shown.hovered.clone();
        self.update_hover();
        let after = self.shown.hovered.clone();
        if before.first() != after.first() {
            self.boundary(&before, &after);
        }
        self.shown
            .hovered
            .first()
            .copied()
            .filter(|&node| self.shown.document.contains(node))
    }

    /// The boundary events of the pointer moving from the element first in
    /// `before` to the one first in `after`, each list it and its
    /// ancestors: `pointerout` at the one left, `pointerleave` at each
    /// left, innermost first, `pointerover` at the one entered,
    /// `pointerenter` at each entered, outermost first; then the mouse
    /// events of the same.
    pub(super) fn boundary(&mut self, before: &[NodeId], after: &[NodeId]) {
        if !self.scripts_run() {
            return;
        }
        let (old, new) = (before.first().copied(), after.first().copied());
        for (interface, prefix) in [("PointerEvent", "pointer"), ("MouseEvent", "mouse")] {
            if let Some(old) = old.filter(|&node| self.shown.document.contains(node)) {
                let event = self.mouse_event(interface, &format!("{prefix}out"), old, -1, 0, new);
                self.fire(js::Target::Node(scripts::handle(old)), event);
            }
            for &node in before.iter().filter(|node| !after.contains(node)) {
                if self.shown.document.contains(node) {
                    let event =
                        self.mouse_event(interface, &format!("{prefix}leave"), node, -1, 0, new);
                    self.fire(js::Target::Node(scripts::handle(node)), event);
                }
            }
            if let Some(new) = new.filter(|&node| self.shown.document.contains(node)) {
                let event = self.mouse_event(interface, &format!("{prefix}over"), new, -1, 0, old);
                self.fire(js::Target::Node(scripts::handle(new)), event);
            }
            for &node in after.iter().rev().filter(|node| !before.contains(node)) {
                if self.shown.document.contains(node) {
                    let event =
                        self.mouse_event(interface, &format!("{prefix}enter"), node, -1, 0, old);
                    self.fire(js::Target::Node(scripts::handle(node)), event);
                }
            }
        }
    }

    /// A pointer or mouse event of `kind` at `target` (M26.5): bubbling,
    /// cancelable and composed but for the enter and leave events; at the
    /// pointer's point, on the page and from the target's padding edge;
    /// with the buttons held, the modifier keys and `button`, which a
    /// mouse event's move makes 0 and a pointer event's -1; `detail` the
    /// press's count; the mouse's pointer, id 1 and primary, its pressure
    /// a half while a button is held.
    pub(super) fn mouse_event(
        &mut self,
        interface: &'static str,
        kind: &str,
        target: NodeId,
        button: i16,
        detail: u32,
        related: Option<NodeId>,
    ) -> js::EventInit {
        use js::Field::{Bool, Node, Number, String as Text, Window};
        let (x, y) = self.pointer.unwrap_or_default();
        let (ox, oy) = self.padding_offset(target, x, y);
        let edge = kind.ends_with("enter") || kind.ends_with("leave");
        let pointer = interface == "PointerEvent";
        let button = if !pointer && button < 0 { 0 } else { button };
        let m = self.modifiers;
        let mut event = js::EventInit::new(interface, kind)
            .with("bubbles", Bool(!edge))
            .with("cancelable", Bool(!edge))
            .with("composed", Bool(!edge))
            .with("view", Window)
            .with("detail", Number(f64::from(detail)))
            .with("clientX", Number(f64::from(x)))
            .with("clientY", Number(f64::from(y)))
            .with("screenX", Number(f64::from(x)))
            .with("screenY", Number(f64::from(y)))
            .with("pageX", Number(f64::from(x)))
            .with("pageY", Number(f64::from(y + self.shown.scroll_y)))
            .with("offsetX", Number(f64::from(ox)))
            .with("offsetY", Number(f64::from(oy)))
            .with("button", Number(f64::from(button)))
            .with("buttons", Number(f64::from(self.buttons)))
            .with("shiftKey", Bool(m.shift))
            .with("ctrlKey", Bool(m.ctrl))
            .with("altKey", Bool(m.alt))
            .with("metaKey", Bool(m.meta))
            .with("relatedTarget", Node(related.map(scripts::handle)));
        if pointer {
            let (id, kind) = if self.touching {
                (2.0, "touch")
            } else {
                (1.0, "mouse")
            };
            event = event
                .with("pointerId", Number(id))
                .with("pointerType", Text(kind.to_owned()))
                .with("isPrimary", Bool(true))
                .with(
                    "pressure",
                    Number(if self.buttons != 0 { 0.5 } else { 0.0 }),
                );
        }
        event
    }

    /// The point `(x, y)` from `node`'s padding edge: from its first box's,
    /// in that box's coordinates, as the paint order places it; the
    /// point itself when it has none.
    pub(super) fn padding_offset(&mut self, node: NodeId, x: f32, y: f32) -> (f32, f32) {
        let (width, height) = self.viewport;
        if width == 0 {
            return (x, y);
        }
        let (scroll_y, offsets) = self.drawn_offsets();
        let viewport = Viewport {
            width: width as f32,
            height: height as f32,
            scroll_y,
        };
        let layout = self.layout(width as f32);
        let mut points: Vec<(f32, f32)> = vec![(x, y)];
        let mut passed = 0u32;
        for step in paint_order(&layout.roots, viewport, &offsets) {
            if passed > 0 {
                match step {
                    Step::PushGroup { .. } => passed += 1,
                    Step::PopGroup => passed -= 1,
                    _ => {}
                }
                continue;
            }
            match step {
                Step::Box { fragment, rect, .. }
                    if fragment.node == node && fragment.generated.is_none() =>
                {
                    let (px, py) = points[points.len() - 1];
                    let padding = padding_box(fragment, rect);
                    return (px - padding.x, py - padding.y);
                }
                Step::PushGroup { matrix, .. } => {
                    let (px, py) = points[points.len() - 1];
                    match matrix.inverse().and_then(|inverse| inverse.project(px, py)) {
                        Some(inside) => points.push(inside),
                        None => passed = 1,
                    }
                }
                Step::PopGroup if points.len() > 1 => {
                    points.pop();
                }
                _ => {}
            }
        }
        (x, y)
    }

    /// The element and its element ancestors, in the flat tree (D68):
    /// a host's around what is in its shadow tree.
    pub(super) fn chain(&self, node: NodeId) -> Vec<NodeId> {
        let document = &self.shown.document;
        std::iter::once(node)
            .chain(document.flat_ancestors(node))
            .filter(|&node| document.is_element(node))
            .collect()
    }

    /// The elements `:hover` and `:active` reach from `node`: it and its
    /// flat tree ancestors, up to the first in the top layer, whose box
    /// is the viewport's and not its ancestors' (gap batch H), as the
    /// reference browser stops them.
    pub(super) fn hover_chain(&self, node: NodeId) -> Vec<NodeId> {
        let document = &self.shown.document;
        let mut chain = Vec::new();
        for at in std::iter::once(node).chain(document.flat_ancestors(node)) {
            if !document.is_element(at) {
                continue;
            }
            chain.push(at);
            if document.in_top_layer(at) {
                break;
            }
        }
        chain
    }

    /// The nearest element that is an inclusive ancestor of both, where a
    /// click goes (UI Events section 4.3.3).
    pub(super) fn common_ancestor(&self, a: NodeId, b: NodeId) -> Option<NodeId> {
        let document = &self.shown.document;
        if !document.contains(a) || !document.contains(b) {
            return None;
        }
        let around_b = self.chain(b);
        self.chain(a)
            .into_iter()
            .find(|node| around_b.contains(node))
    }

    /// Sets `flag` on the elements of `chain`, clearing it from those
    /// that had it in the chain before: the active elements, the only
    /// ones kept so.
    pub(super) fn set_flag(&mut self, flag: ElementState, chain: Vec<NodeId>) {
        let old = std::mem::replace(&mut self.shown.active, chain);
        let document = &mut self.shown.document;
        for &node in old.iter().filter(|node| !self.shown.active.contains(node)) {
            let _ = document.set_state(node, document.state(node).with(flag, false));
        }
        for &node in &self.shown.active {
            let _ = document.set_state(node, document.state(node).with(flag, true));
        }
        let changes = self.shown.document.take_changes();
        if !changes.is_empty() {
            self.document_changed(changes);
        }
    }

    /// The link `node` is in: the nearest `a` or `area` with an `href` at
    /// or above it, and where it goes.
    pub(super) fn link_around(&self, node: NodeId) -> Option<Link> {
        let document = &self.shown.document;
        let (node, href) = std::iter::once(node)
            .chain(document.flat_ancestors(node))
            .find_map(|node| {
                matches!(document.tag(node), Some("a" | "area"))
                    .then(|| document.attr(node, "href").map(|href| (node, href)))
                    .flatten()
            })?;
        let url = self.shown.page.resolve(document, href)?;
        Some(Link {
            page: self.shown.page.id(),
            node,
            url,
        })
    }

    /// A click's activation behaviour (HTML section 6.5) when no script
    /// runs it, of the nearest element around the target that has one:
    /// a link followed; a checkbox toggled or a radio button checked
    /// (M26.8); a label's control focused and activated, unless the click
    /// was in it.
    pub(super) fn activate(&mut self, node: NodeId) {
        let document = &self.shown.document;
        let button = |n: NodeId| {
            (dom::forms::is_submit_button(document, n) || dom::forms::is_reset_button(document, n))
                && !dom::forms::actually_disabled(document, n)
                && dom::forms::form_owner(document, n).is_some()
        };
        let activator = std::iter::once(node)
            .chain(document.flat_ancestors(node))
            .find(|&n| match document.tag(n) {
                Some("a" | "area") => document.attr(n, "href").is_some(),
                _ if button(n) => true,
                Some("input") => {
                    matches!(dom::forms::input_type(document, n), "checkbox" | "radio")
                        && !dom::forms::actually_disabled(document, n)
                }
                Some("label") => dom::forms::labeled_control(document, n).is_some(),
                _ => top_layer::is_invoker(document, n),
            });
        let Some(activator) = activator else {
            return;
        };
        // A submit or reset button submits or resets its form (M26.9).
        if button(activator)
            && let Some(form) = dom::forms::form_owner(document, activator)
        {
            if dom::forms::is_submit_button(document, activator) {
                self.submit_form(form, Some(activator), false);
            } else {
                self.reset_form(form);
            }
            return;
        }
        // A button's command or popover target (gap batch H).
        if self.invoke(activator) {
            return;
        }
        let document = &self.shown.document;
        match document.tag(activator) {
            Some("input") => {
                let checked = dom::forms::checkedness(document, activator);
                let radio = dom::forms::input_type(document, activator) == "radio";
                let document = &mut self.shown.document;
                let _ = dom::forms::set_checkedness(document, activator, radio || !checked, true);
                let _ = dom::forms::set_indeterminate(document, activator, false);
                let _ = dom::validity::set_user_validity(document, activator, true);
                self.state_changed();
            }
            Some("label") => {
                let Some(control) = dom::forms::labeled_control(document, activator) else {
                    return;
                };
                if document.is_inclusive_ancestor(control, node) {
                    return;
                }
                self.cached_styles();
                let styles = self.shown.styled.as_ref().map(|styled| &styled.styles);
                if focus::focusable(&self.shown.document, styles, control) {
                    let visible = dom::forms::is_text_control(&self.shown.document, control);
                    self.focus(Some(control), visible, false);
                }
                self.activate(control);
            }
            _ => {
                if let Some(link) = self.link_around(activator) {
                    self.follow_link(&link);
                }
            }
        }
    }

    /// The hovered elements as the pointer and the page now stand: the
    /// element under the pointer and its ancestors.
    pub(super) fn update_hover(&mut self) {
        // A point in the viewport that hits nothing, past the root's box
        // or on what is inert, is the root element's, as the reference
        // browser and CSSOM View's `elementsFromPoint` have it.
        let (width, height) = self.viewport;
        let hit = self.pointer.and_then(|(x, y)| {
            self.hit_test(x, y).or_else(|| {
                (x >= 0.0 && y >= 0.0 && x < width as f32 && y < height as f32)
                    .then(|| self.shown.document.document_element())
                    .flatten()
            })
        });
        let chain = hit.map(|node| self.hover_chain(node)).unwrap_or_default();
        self.set_hovered(chain);
    }

    /// Hovers `chain`, unhovering the elements hovered before that are
    /// not in it; the restyle follows from the state's changes.
    pub(super) fn set_hovered(&mut self, chain: Vec<NodeId>) {
        if chain == self.shown.hovered {
            return;
        }
        let old = std::mem::replace(&mut self.shown.hovered, chain);
        let document = &mut self.shown.document;
        for &node in old.iter().filter(|node| !self.shown.hovered.contains(node)) {
            let state = document.state(node).with(ElementState::HOVER, false);
            let _ = document.set_state(node, state);
        }
        for &node in &self.shown.hovered {
            let state = document.state(node).with(ElementState::HOVER, true);
            let _ = document.set_state(node, state);
        }
        let changes = self.shown.document.take_changes();
        if !changes.is_empty() {
            self.document_changed(changes);
        }
        self.interest_changed();
    }

    /// `:target` (M26.4): the element the document's URL's fragment
    /// indicates, as it now stands.
    pub(super) fn update_target(&mut self) {
        let target =
            self.shown.page.url().and_then(Url::fragment).and_then(
                |fragment| match indicated_part(&self.shown.document, fragment) {
                    Some(Indicated::Element(element)) => Some(element),
                    _ => None,
                },
            );
        if target == self.shown.target {
            return;
        }
        let document = &mut self.shown.document;
        if let Some(old) = self.shown.target {
            let _ = document.set_state(old, document.state(old).with(ElementState::TARGET, false));
        }
        if let Some(new) = target {
            let _ = document.set_state(new, document.state(new).with(ElementState::TARGET, true));
        }
        self.shown.target = target;
        let changes = self.shown.document.take_changes();
        if !changes.is_empty() {
            self.document_changed(changes);
        }
    }
}
