//! The window's contents and what input does to them (M15,
//! docs/design/navigation.md, "The toolbar" and "Keys and the
//! pointer"): the tab strip across the top (M37, docs/design/chrome.md,
//! "Tabs"), the toolbar under it, the tab shown's page under that, a site's
//! permission prompt over the page's top (M33.4), the status
//! bubble at the page's bottom left, the DevTools panel under the page
//! while it is open (M36), and the keys, the pointer, the
//! input method and the clipboard made calls on the engine and the
//! toolbar. Its input comes in the shell's own small types rather than
//! winit's, so that tests drive it with an engine and the test server;
//! the window, the surface and the OS's clipboard stay in `main`.

use std::time::{Duration, Instant};

use engine::address::{self, Address};
use engine::{Engine, FrameTime, Link, LoadState, PermissionPrompt, Preferences, Url, View};
use ui::{
    Action, Choice, FieldState, PageState, PromptBar, StatusBubble, StripAction, TabItem, TabStrip,
    TooLong, Toolbar,
};

use crate::devtools::Router;
use crate::internal::Pages;
use crate::keys::{self, Key, Modifiers, Platform, Shortcut};
use crate::windows::WindowRequest;

/// The tab strip's height (M37): the toolbar starts below it.
const STRIP: f32 = ui::tabs::HEIGHT as f32;
/// The strip's and the toolbar's height: the page starts below them.
const TOP: f32 = STRIP + ui::HEIGHT as f32;
/// The most tabs a window holds (M37).
pub(crate) const MAX_TABS: usize = 500;
/// The most tabs closed the window keeps, to open again (M37).
pub(crate) const MAX_CLOSED: usize = 10;
/// The most renderers the windows' tabs keep alive together (M37),
/// shared out among the windows: past a window's share, its hidden tab
/// least recently shown is discarded.
pub(crate) const MAX_ALL_RENDERERS: usize = 48;
/// One wheel notch, or one arrow key, scrolls this far.
pub(crate) const LINE_PX: f32 = 40.0;
/// Presses of the left button at most this long apart, and this far,
/// are a double click, and three a triple click.
const MULTI_CLICK_TIME: Duration = Duration::from_millis(500);
const MULTI_CLICK_DISTANCE: f32 = 4.0;
/// The share of the window under the toolbar the DevTools panel takes
/// while it is open (M36): the page has the rest, above it.
pub(crate) const PANEL_SHARE: f32 = 0.4;

/// The OS's clipboard, as the session reaches it: an error is what to
/// tell the user.
pub(crate) trait Clipboard {
    fn get(&mut self) -> Result<String, String>;
    fn set(&mut self, text: &str) -> Result<(), String>;
}

/// What has the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Focus {
    Field,
    Page,
    /// The DevTools panel (M36).
    Panel,
}

/// A mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Button {
    Left,
    /// The middle button, or the wheel's.
    Middle,
    Right,
    Back,
    Forward,
    Other,
}

/// The pointer's shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    Arrow,
    /// Over a link.
    Hand,
    /// An I-beam, over the address field or a text control.
    Text,
    /// Another the page's `cursor` names (M26.4).
    Page(engine::Cursor),
}

/// What the left button was pressed on, while it is held.
enum Held {
    /// The tab strip (M37).
    Strip,
    Toolbar,
    /// The scrollbar's thumb, grabbed this far below its top.
    Thumb(f32),
    /// The scrollbar across's thumb, grabbed this far right of its left
    /// edge.
    ThumbAcross(f32),
    /// The scrollbar's track, which the press scrolled by a page.
    Track,
    /// The page, which was given the press (M26.5).
    Page,
    /// The DevTools panel, which was given the press (M36).
    Panel,
}

/// A press of the left button: when and where, and how many presses in
/// a row it made.
struct Press {
    at: Duration,
    x: f32,
    y: f32,
    count: u32,
}

/// A tab the window holds but does not show (M37): its view and its
/// DevTools panel put aside, hidden; or, discarded, its URL and title
/// alone, to be loaded again when it is shown. Kept boxed, so that a
/// tab shown or put aside moves no view across the stack: a page's
/// scripts may use only `js::MAX_SCRIPT_STACK` below where its runtime
/// began, and a tab switch runs them (`visibilitychange`).
struct Parked<V> {
    view: Option<Box<V>>,
    panel: Option<Box<V>>,
    panel_keys: bool,
    router: Router,
    /// Whether the address field had the keyboard, and what it held of
    /// the tab's own.
    field: bool,
    field_state: FieldState,
    /// A discarded tab's URL and title.
    url: Option<Url>,
    title: String,
    /// When it was last shown, as the count of tabs shown.
    shown: u64,
}

/// The window's contents: the page an engine shows (M15), or one a
/// renderer shows, through the browser's proxy of it (M34.5); and the
/// other tabs (M37).
pub(crate) struct Session<V: View = Engine> {
    /// The tab shown's view.
    engine: V,
    /// Every tab, in the strip's order: the one shown a `None`, its
    /// parts in the session's own fields; and its index.
    tabs: Vec<Option<Box<Parked<V>>>>,
    active: usize,
    /// What makes a new tab's view, of the window's profile.
    maker: Box<dyn FnMut() -> V>,
    strip: TabStrip,
    /// Whether the middle button was pressed on the strip, while it is
    /// held.
    strip_middle: bool,
    /// How many times a tab was shown: a parked tab's `shown`.
    shows: u64,
    /// The last switch's time by its parts, milliseconds.
    switched: Vec<(&'static str, f64)>,
    /// Whether the window is hidden, and the preferences its views are
    /// given, for each new one.
    hidden: bool,
    preferences: Option<Preferences>,
    /// Whether the last tab was closed: the window is to close.
    closing: bool,
    /// The windows the window asked the browser for since it last asked
    /// (M37); whether it is private; and how many renderers its tabs may
    /// keep alive, its share of [`MAX_ALL_RENDERERS`].
    window_requests: Vec<WindowRequest>,
    private: bool,
    renderer_budget: usize,
    /// The URLs of the tabs closed last, the last at the end.
    closed: Vec<Url>,
    /// Whether the tabs pages asked for are being opened: the opening
    /// syncs, which opens none again.
    opening: bool,
    /// What answers the browser's own pages (M37).
    pages: Pages,
    /// The window's profile's context (M37): its settings, applied when
    /// they change; the command line's word on scripts and the colour
    /// scheme, which the settings do not override; and the tabs' URLs as
    /// last kept for the session restored.
    context: engine::Context,
    settings_seen: Option<u64>,
    forced: Forced,
    base_preferences: Option<Preferences>,
    kept_session: Vec<String>,
    toolbar: Toolbar,
    bubble: StatusBubble,
    /// The permission prompt the engine wants shown (M33.4), its bar, and
    /// which one the last frame showed.
    prompt: Option<PermissionPrompt>,
    prompt_bar: PromptBar,
    drawn_prompt: Option<u64>,
    /// Whether the page shown is unresponsive, its input unanswered
    /// (2026-11-26), in a window focused with no DevTools panel open, as
    /// Chrome shows its dialog; and whether the last frame showed it. Its
    /// bar takes the prompt's place.
    hang: bool,
    drawn_hang: bool,
    /// Where the page shown was last told the pointer is, none when it is
    /// to be told again: when the pointer moved, a frame was drawn (what
    /// is under it may have moved), it left the page, or another tab was
    /// shown. Told at every wake, a page heard a move, and hit-tested,
    /// for each message any renderer sent (2026-11-26).
    page_hovered: Option<(f32, f32)>,
    /// How many moves the page was told of, for the tests.
    #[cfg(test)]
    hover_sends: u64,
    /// The page's dialog the tab has open (gap batch A, D43), its sheet,
    /// and whether the last frame showed it as it is.
    dialog: Option<engine::UserDialog>,
    dialog_sheet: ui::DialogSheet,
    dialog_drawn: bool,
    clipboard: Box<dyn Clipboard>,
    platform: Platform,
    mods: Modifiers,
    /// The window's size.
    size: (u32, u32),
    /// The window's scale factor (M32.4): device pixels to a CSS pixel.
    /// The session's own positions and sizes are CSS pixels; the window's
    /// are device pixels, divided by it on the way in.
    scale: f32,
    /// Where the pointer was last, in the window, and whether it is in
    /// the window still.
    pointer: (f32, f32),
    inside: bool,
    held: Option<Held>,
    last_press: Option<Press>,
    /// The link under the pointer.
    hover: Option<Link>,
    /// The cursor the page gives the point under the pointer (M26.4).
    cursor: engine::Cursor,
    /// The latest notice, shown until the next input.
    notice: Option<String>,
    /// Whether an input method is composing text.
    composing: bool,
    /// Whether the window has the system's focus (M26.6).
    window_focused: bool,
    /// The URL the command line asked for, until the first result of
    /// its load: a failure, or an encoding that cannot be decoded, is
    /// reported on standard error.
    start: Option<Url>,
    reports: Vec<String>,
    title: String,
    /// What the status bubble said in the last frame.
    drawn_bubble: Option<String>,
    /// Whether the window's last frame had something over the page or
    /// beside it (a prompt, a dialog, the bubble, the panel), and whether
    /// a frame was drawn elsewhere since (a journey's): either way the
    /// window's next frame is drawn whole (2026-12-09).
    overlaid: bool,
    window_stale: bool,
    /// The damage the page's view gave with its last frame, for tests.
    #[cfg(test)]
    view_damage: Option<Vec<(u32, u32)>>,
    /// The DevTools panel while it is open (M36): a view of the same kind
    /// as the page's, showing the panel's page; whether it has the
    /// keyboard; the cursor it gives the point under the pointer; and
    /// what passes messages between it and the page.
    panel: Option<V>,
    panel_keys: bool,
    panel_cursor: engine::Cursor,
    router: Router,
    /// The window's size in device pixels, which the regions are cut of.
    device: (u32, u32),
}

impl<V: View> Session<V> {
    /// A session showing `start`, or `about:mirel` with the address
    /// field focused when the command line asked for nothing.
    pub(crate) fn new(
        mut engine: V,
        maker: Box<dyn FnMut() -> V>,
        context: engine::Context,
        clipboard: Box<dyn Clipboard>,
        platform: Platform,
        start: Option<Url>,
    ) -> Session<V> {
        let fonts = engine.fonts().clone();
        engine.navigate(
            start
                .clone()
                .unwrap_or_else(|| start_url(&context.settings())),
        );
        let mut session = Session {
            engine,
            tabs: vec![None],
            active: 0,
            maker,
            strip: TabStrip::new(fonts.clone()),
            strip_middle: false,
            shows: 1,
            switched: Vec::new(),
            hidden: false,
            preferences: None,
            closing: false,
            window_requests: Vec::new(),
            private: false,
            renderer_budget: MAX_ALL_RENDERERS,
            closed: Vec::new(),
            opening: false,
            pages: Pages::new(Box::new(crate::platform::open_path)),
            context,
            settings_seen: None,
            forced: Forced::default(),
            base_preferences: None,
            kept_session: Vec::new(),
            toolbar: Toolbar::new(fonts.clone()),
            prompt: None,
            prompt_bar: PromptBar::new(fonts.clone()),
            drawn_prompt: None,
            hang: false,
            drawn_hang: false,
            page_hovered: None,
            #[cfg(test)]
            hover_sends: 0,
            dialog: None,
            dialog_sheet: ui::DialogSheet::new(fonts.clone()),
            dialog_drawn: true,
            bubble: StatusBubble::new(fonts),
            clipboard,
            platform,
            mods: Modifiers::default(),
            size: (0, 0),
            scale: 1.0,
            pointer: (0.0, 0.0),
            inside: false,
            held: None,
            last_press: None,
            hover: None,
            cursor: engine::Cursor::Default,
            notice: None,
            composing: false,
            window_focused: true,
            start: start.clone(),
            reports: Vec::new(),
            title: String::new(),
            drawn_bubble: None,
            overlaid: true,
            window_stale: true,
            #[cfg(test)]
            view_damage: None,
            panel: None,
            panel_keys: false,
            panel_cursor: engine::Cursor::Default,
            router: Router::default(),
            device: (0, 0),
        };
        session.sync();
        if start.is_none() {
            session.toolbar.focus();
        }
        session.sync_window_focus();
        session
    }

    /// How many tabs the window holds, and the index of the one shown
    /// (M37).
    #[cfg(test)]
    pub(crate) fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    #[cfg(test)]
    pub(crate) fn active(&self) -> usize {
        self.active
    }

    /// Whether the last tab was closed: the window is to close (M37).
    pub(crate) fn wants_close(&self) -> bool {
        self.closing
    }

    /// The windows asked for since this was last asked (M37): by the
    /// keys, or from `about:profiles`.
    pub(crate) fn take_window_requests(&mut self) -> Vec<WindowRequest> {
        std::mem::take(&mut self.window_requests)
    }

    /// Says `notice` until the next input (M37).
    pub(crate) fn tell(&mut self, notice: String) {
        self.notice = Some(notice);
    }

    /// Closes the window, its tabs with it (M37).
    pub(crate) fn close_window(&mut self) {
        if self.closing {
            return;
        }
        self.engine.closed();
        for parked in self.tabs.iter_mut().flatten() {
            if let Some(view) = &mut parked.view {
                view.closed();
            }
        }
        self.closing = true;
    }

    /// Makes the window a private one (M37): its strip marked and its
    /// title saying so.
    pub(crate) fn set_private(&mut self, private: bool) {
        self.private = private;
        self.strip.set_private(private);
        self.sync();
    }

    /// Whether the window is a private one.
    #[cfg(test)]
    pub(crate) fn is_private(&self) -> bool {
        self.private
    }

    /// The profile the window keeps, by the name `about:profiles` gives
    /// it, and the folder the profiles are in (M37).
    pub(crate) fn set_profiles(&mut self, name: String, root: Option<std::path::PathBuf>) {
        self.pages.set_profiles(name, root);
    }

    /// Lets the window's tabs keep `budget` renderers alive (M37): its
    /// share, among the windows, of [`MAX_ALL_RENDERERS`].
    pub(crate) fn set_renderer_budget(&mut self, budget: usize) {
        self.renderer_budget = budget.max(1);
        self.cap_renderers();
    }

    /// The tabs as the strip shows them.
    pub(crate) fn tab_items(&self) -> Vec<TabItem> {
        let item = |view: &V| TabItem {
            title: tab_title(&view.title(), view.url()),
            loading: *view.load_state() == LoadState::Loading,
        };
        self.tabs
            .iter()
            .map(|tab| match tab {
                None => item(&self.engine),
                Some(parked) if parked.view.is_some() => {
                    item(parked.view.as_deref().expect("a view"))
                }
                Some(parked) => TabItem {
                    title: tab_title(&parked.title, parked.url.as_ref()),
                    loading: false,
                },
            })
            .collect()
    }

    /// A new tab's view, of the window's profile, under its scale and
    /// preferences, hidden, sized as the page would be.
    fn make_view(&mut self) -> V {
        let mut view = (self.maker)();
        view.set_scale_factor(self.scale);
        if let Some(preferences) = self.preferences {
            view.set_preferences(preferences);
        }
        let settings = self.context.settings();
        view.set_scripting(self.forced.scripts.unwrap_or(settings.scripts));
        view.set_languages(settings.languages.clone());
        view.set_hidden(true);
        view.set_window_focus(false);
        let (width, height) = self.size;
        view.set_viewport(width, height.saturating_sub(TOP as u32));
        view
    }

    /// Opens a tab after the one shown, showing `url` or else the start
    /// page with the address field focused, and shows it if `show`
    /// (M37); whether there was room for it.
    pub(crate) fn new_tab(&mut self, url: Option<Url>, show: bool) -> bool {
        self.insert_tab(url, show, self.active + 1, false)
    }

    /// Opens a tab at `at` in the strip, as [`Session::new_tab`] does; a
    /// script's if `by_script`, which its `window.close()` closes.
    fn insert_tab(&mut self, url: Option<Url>, show: bool, at: usize, by_script: bool) -> bool {
        if self.tabs.len() >= MAX_TABS {
            self.notice = Some(format!("A window holds at most {MAX_TABS} tabs"));
            return false;
        }
        let mut view = self.make_view();
        view.set_opened_by_script(by_script);
        let field = url.is_none();
        let settings = self.context.settings();
        let new_tab = match settings.new_tab_start {
            true => start_url(&settings),
            false => blank(),
        };
        view.navigate(url.unwrap_or(new_tab));
        let at = at.min(self.tabs.len());
        self.tabs.insert(
            at,
            Some(Box::new(Parked {
                view: Some(Box::new(view)),
                panel: None,
                panel_keys: false,
                router: Router::default(),
                field,
                field_state: FieldState::default(),
                url: None,
                title: String::new(),
                shown: self.shows,
            })),
        );
        if show {
            self.switch_to(at);
        }
        self.cap_renderers();
        self.sync();
        true
    }

    /// Shows tab `index`, the one shown put aside, hidden (M37). A
    /// discarded tab is loaded again.
    pub(crate) fn switch_to(&mut self, index: usize) {
        if index == self.active || index >= self.tabs.len() {
            return;
        }
        let Some(mut incoming) = self.tabs[index].take() else {
            return;
        };
        let began = Instant::now();
        let mut mark = {
            let mut last = began;
            move |marks: &mut Vec<(&'static str, f64)>, what: &'static str| {
                let now = Instant::now();
                marks.push((what, (now - last).as_secs_f64() * 1000.0));
                last = now;
            }
        };
        let mut marks = Vec::new();
        let view = match incoming.view.take() {
            Some(view) => *view,
            None => {
                let mut view = self.make_view();
                if let Some(url) = incoming.url.take() {
                    view.navigate(url);
                }
                view
            }
        };
        let field = self.toolbar.is_focused();
        self.toolbar.blur();
        let field_state = self.toolbar.take_state();
        mark(&mut marks, "view");
        let mut left = std::mem::replace(&mut self.engine, view);
        self.page_hovered = None;
        left.set_hidden(true);
        left.set_window_focus(false);
        left.pointer_leave();
        mark(&mut marks, "hide");
        // A thumb held is let go with the tab.
        if matches!(self.held, Some(Held::Thumb(_))) {
            left.hold_scrollbar(false);
        }
        let mut left_panel =
            std::mem::replace(&mut self.panel, incoming.panel.take().map(|panel| *panel));
        if let Some(panel) = &mut left_panel {
            panel.set_hidden(true);
            panel.set_window_focus(false);
        }
        let left_keys = std::mem::replace(&mut self.panel_keys, incoming.panel_keys);
        let left_router = std::mem::replace(&mut self.router, std::mem::take(&mut incoming.router));
        self.shows += 1;
        self.tabs[self.active] = Some(Box::new(Parked {
            view: Some(Box::new(left)),
            panel: left_panel.map(Box::new),
            panel_keys: left_keys,
            router: left_router,
            field,
            field_state,
            url: None,
            title: String::new(),
            shown: self.shows,
        }));
        self.active = index;
        self.pages.reset();
        mark(&mut marks, "park");
        self.engine.set_hidden(self.hidden);
        mark(&mut marks, "show");
        if let Some(panel) = &mut self.panel {
            panel.set_hidden(self.hidden);
        }
        self.hover = None;
        self.held = None;
        self.notice = None;
        self.toolbar.restore(incoming.field_state);
        if incoming.field {
            self.toolbar.focus();
        }
        self.place_views();
        mark(&mut marks, "place");
        self.sync_window_focus();
        mark(&mut marks, "focus");
        self.sync();
        mark(&mut marks, "sync");
        self.refresh_hover();
        mark(&mut marks, "hover");
        self.switched = marks;
    }

    /// The last switch's time by its parts, milliseconds: a journey's.
    pub(crate) fn switched(&self) -> &[(&'static str, f64)] {
        &self.switched
    }

    /// Closes tab `index` (M37): the one shown gives way to the next, or
    /// the one before; the last closes the window.
    pub(crate) fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if self.tabs.len() == 1 {
            self.engine.closed();
            self.closing = true;
            return;
        }
        if index == self.active {
            let next = if index + 1 < self.tabs.len() {
                index + 1
            } else {
                index - 1
            };
            self.switch_to(next);
        }
        let parked = self.tabs.remove(index);
        if index < self.active {
            self.active -= 1;
        }
        if let Some(parked) = parked {
            let url = match &parked.view {
                Some(view) => view.url().cloned(),
                None => parked.url.clone(),
            };
            if let Some(url) = url {
                if self.closed.len() == MAX_CLOSED {
                    self.closed.remove(0);
                }
                self.closed.push(url);
            }
            if let Some(mut view) = parked.view {
                view.closed();
            }
        }
        self.sync();
    }

    /// Shows the downloads page (M37): the tab that shows it, or a new
    /// one.
    pub(crate) fn show_downloads(&mut self) {
        let page = Url::parse(engine::internal::DOWNLOADS).expect("the page's URL parses");
        let showing = self.tabs.iter().position(|tab| match tab {
            None => self.engine.url() == Some(&page),
            Some(parked) => parked.view.as_ref().and_then(|view| view.url()) == Some(&page),
        });
        match showing {
            Some(index) => self.switch_to(index),
            None => {
                self.new_tab(Some(page), true);
            }
        }
    }

    /// Shows `urls`, the session restored (M37): the first in the tab
    /// shown, the others in tabs after it.
    pub(crate) fn restore(&mut self, urls: Vec<Url>) {
        let mut urls = urls.into_iter();
        if let Some(first) = urls.next() {
            self.engine.navigate(first);
        }
        for (k, url) in urls.enumerate() {
            self.insert_tab(Some(url), false, self.active + 1 + k, false);
        }
        self.sync();
    }

    /// The command line's word on scripts and the colour scheme, which
    /// the settings do not override (M37).
    pub(crate) fn set_forced(&mut self, forced: Forced) {
        self.forced = forced;
        self.settings_seen = None;
        self.apply_settings();
    }

    /// `preferences` as the appearance setting has them, unless the
    /// command line chose the colour scheme.
    fn appearance(&self, mut preferences: Preferences) -> Preferences {
        if !self.forced.color_scheme {
            match self.context.settings().appearance {
                engine::settings::Appearance::System => {}
                engine::settings::Appearance::Light => {
                    preferences.color_scheme = engine::ColorScheme::Light;
                }
                engine::settings::Appearance::Dark => {
                    preferences.color_scheme = engine::ColorScheme::Dark;
                }
            }
        }
        preferences
    }

    /// Applies the settings to every tab when they changed since last
    /// (M37): scripts, the appearance, the languages.
    fn apply_settings(&mut self) {
        let seen = self.context.settings_changes();
        if self.settings_seen == Some(seen) {
            return;
        }
        self.settings_seen = Some(seen);
        let settings = self.context.settings();
        let scripts = self.forced.scripts.unwrap_or(settings.scripts);
        let languages = settings.languages.clone();
        let apply = |view: &mut V| {
            view.set_scripting(scripts);
            view.set_languages(languages.clone());
        };
        apply(&mut self.engine);
        for parked in self.tabs.iter_mut().flatten() {
            if let Some(view) = &mut parked.view {
                apply(view);
            }
        }
        if let Some(base) = self.base_preferences {
            self.set_preferences(base);
        }
    }

    /// Keeps the tabs' URLs in the settings when they changed (M37), for
    /// the session restored: pages of the web's alone.
    fn keep_session(&mut self) {
        let mut urls = Vec::new();
        for tab in &self.tabs {
            let url = match tab {
                None => self.engine.url().cloned(),
                Some(parked) => match &parked.view {
                    Some(view) => view.url().cloned(),
                    None => parked.url.clone(),
                },
            };
            if let Some(url) = url.filter(|url| matches!(url.scheme(), "http" | "https")) {
                urls.push(url.as_str().to_owned());
            }
        }
        if urls != self.kept_session {
            self.context.keep_session(urls.clone());
            self.kept_session = urls;
        }
    }

    /// The window's context (M37).
    #[cfg(test)]
    pub(crate) fn context(&self) -> &engine::Context {
        &self.context
    }

    /// The profile kept is in `folder`, for `about:version`; none is,
    /// with none.
    pub(crate) fn set_profile_folder(&mut self, folder: Option<std::path::PathBuf>) {
        self.pages.set_profile_folder(folder);
    }

    /// What opens a downloaded file from now on: the tests'.
    #[cfg(test)]
    pub(crate) fn set_opener(&mut self, opener: crate::internal::Opener) {
        self.pages = Pages::new(opener);
    }

    /// Opens again, shown, the tab closed last (M37).
    pub(crate) fn reopen_tab(&mut self) {
        if let Some(url) = self.closed.pop() {
            self.new_tab(Some(url), true);
        }
    }

    /// Opens the tabs the views of the tabs asked for, each after the one
    /// that asked, and closes those a script asked to close (M37).
    fn open_asked(&mut self) {
        let mut asked = Vec::new();
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            let view = match tab {
                None => Some(&mut self.engine),
                Some(parked) => parked.view.as_deref_mut(),
            };
            if let Some(view) = view {
                let opened = view.take_opened();
                let close = view.take_close_request();
                if !opened.is_empty() || close {
                    asked.push((index, opened, close));
                }
            }
        }
        // The last tabs first, so that each one's index holds.
        for (index, opened, close) in asked.into_iter().rev() {
            for (k, tab) in opened.into_iter().enumerate() {
                let show = tab.show && index == self.active;
                self.insert_tab(Some(tab.url), show, index + 1 + k, tab.by_script);
            }
            if close {
                self.close_tab(index);
            }
        }
    }

    /// Moves the tab at `from` to `to` in the strip (M37).
    pub(crate) fn move_tab(&mut self, from: usize, to: usize) {
        if from >= self.tabs.len() || to >= self.tabs.len() || from == to {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = if from == self.active {
            to
        } else if from < self.active && to >= self.active {
            self.active - 1
        } else if from > self.active && to <= self.active {
            self.active + 1
        } else {
            self.active
        };
        self.sync();
    }

    /// Lets go of a hidden tab's renderers (M37): its page is loaded
    /// again from its URL when it is next shown.
    pub(crate) fn discard(&mut self, index: usize) {
        if let Some(Some(parked)) = self.tabs.get_mut(index)
            && let Some(view) = parked.view.take()
        {
            parked.url = view.url().cloned();
            parked.title = view.title();
            parked.panel = None;
            parked.panel_keys = false;
        }
    }

    /// Discards the hidden tabs least recently shown while the window's
    /// tabs keep more than their budget of renderers alive.
    fn cap_renderers(&mut self) {
        loop {
            let count = |view: &V| view.renderer_count();
            let mut total = count(&self.engine) + self.panel.as_ref().map_or(0, count);
            for parked in self.tabs.iter().flatten() {
                total += parked.view.as_deref().map_or(0, count);
                total += parked.panel.as_deref().map_or(0, count);
            }
            if total <= self.renderer_budget {
                return;
            }
            let shown: Vec<Option<u64>> = self
                .tabs
                .iter()
                .map(|tab| match tab {
                    Some(parked) if parked.view.is_some() => Some(parked.shown),
                    _ => None,
                })
                .collect();
            match least_recently_shown(&shown) {
                Some(index) => self.discard(index),
                None => return,
            }
        }
    }

    /// Whether the frame drawn holds the page's own pixels (M35.6).
    pub(crate) fn has_page_frame(&self) -> bool {
        self.engine.has_page_frame()
    }

    #[cfg(test)]
    pub(crate) fn engine(&self) -> &V {
        &self.engine
    }

    #[cfg(test)]
    pub(crate) fn engine_mut(&mut self) -> &mut V {
        &mut self.engine
    }

    /// Writes to the profile what changed since it was last written
    /// (M28): the window has closed.
    pub(crate) fn flush_profile(&mut self) -> Result<(), String> {
        self.engine.flush_profile().map_err(|e| e.to_string())
    }

    #[cfg(test)]
    pub(crate) fn toolbar(&self) -> &Toolbar {
        &self.toolbar
    }

    /// What has the keyboard.
    pub(crate) fn focus(&self) -> Focus {
        if self.toolbar.is_focused() {
            Focus::Field
        } else if self.panel_keys && self.panel.is_some() {
            Focus::Panel
        } else {
            Focus::Page
        }
    }

    /// The DevTools panel, while it is open (M36).
    #[cfg(test)]
    pub(crate) fn panel_mut(&mut self) -> Option<&mut V> {
        self.panel.as_mut()
    }

    /// The rows of a window `height` device pixels tall, top to bottom:
    /// the tab strip's and the toolbar's, the page's, and the DevTools
    /// panel's (M36), none while it is closed.
    fn rows(&self, height: u32) -> (u32, u32, u32) {
        let bar =
            (ui::rows(ui::tabs::HEIGHT, self.scale) + ui::rows(ui::HEIGHT, self.scale)).min(height);
        let rest = height - bar;
        let panel = match self.panel {
            Some(_) => (rest as f32 * PANEL_SHARE).round() as u32,
            None => 0,
        };
        (bar, rest - panel, panel)
    }

    /// Where the DevTools panel starts down the window, in CSS pixels.
    fn panel_top(&self) -> f32 {
        let (bar, page, _) = self.rows(self.device.1);
        (bar + page) as f32 / self.scale
    }

    /// Whether `y` down the window is over the DevTools panel.
    fn in_panel(&self, y: f32) -> bool {
        self.panel.is_some() && y >= self.panel_top()
    }

    /// The page's and the panel's viewports, in CSS pixels, as the
    /// window's size and the panel cut them.
    fn place_views(&mut self) {
        let css = |v: u32| (v as f32 / self.scale).round() as u32;
        let (width, height) = self.size;
        let (_, _, panel) = self.rows(self.device.1);
        let page = height - (TOP as u32).min(height);
        let panel = css(panel).min(page);
        self.engine.set_viewport(width, page - panel);
        if let Some(view) = &mut self.panel {
            view.set_viewport(width, panel);
        }
    }

    /// Opens the DevTools panel under the page, with the keyboard, or
    /// closes it (M36).
    pub(crate) fn toggle_devtools(&mut self) {
        if self.panel.take().is_some() {
            self.panel_keys = false;
        } else {
            self.panel = self.engine.devtools_panel();
            if let Some(panel) = &mut self.panel {
                panel.set_scale_factor(self.scale);
            }
            self.router.opened();
            self.panel_keys = self.panel.is_some();
            self.toolbar.blur();
        }
        self.place_views();
        self.sync_window_focus();
        self.sync();
    }

    /// The window's title.
    pub(crate) fn title(&self) -> &str {
        &self.title
    }

    /// What the status bubble says: where the link under the pointer
    /// goes, or else the latest notice.
    pub(crate) fn bubble_text(&self) -> Option<&str> {
        self.hover
            .as_ref()
            .map(|link| link.url().as_str())
            .or(self.notice.as_deref())
    }

    /// The pointer's shape where it is.
    pub(crate) fn shape(&self) -> Shape {
        let (x, y) = self.pointer;
        // Over the tab strip (M37), the arrow.
        if !self.inside || y < STRIP {
            Shape::Arrow
        } else if y < TOP {
            match self.toolbar.cursor(x, y - STRIP) {
                ui::Cursor::Text => Shape::Text,
                ui::Cursor::Arrow => Shape::Arrow,
            }
        } else if self.in_panel(y) {
            shape_of(self.panel_cursor)
        } else {
            shape_of(self.cursor)
        }
    }

    /// While the field has the keyboard, where its caret is in the
    /// window, `(x, y, w, h)`, for an input method's window to stand
    /// by; otherwise no input method is wanted.
    pub(crate) fn ime_area(&mut self) -> Option<(f32, f32, f32, f32)> {
        match self.focus() {
            Focus::Field => {
                let (x, y, w, h) = self.toolbar.caret_area();
                return Some((x, y + STRIP, w, h));
            }
            Focus::Panel => {
                let top = self.panel_top();
                let (x, y, w, h) = self.panel.as_mut()?.caret_area()?;
                return Some((x, y + top, w, h));
            }
            Focus::Page => {}
        }
        // The page's text control focused (M26.8), below the toolbar.
        let (x, y, w, h) = self.engine.caret_area()?;
        Some((x, y + TOP, w, h))
    }

    /// What is to be reported on standard error since this was last
    /// asked.
    pub(crate) fn take_reports(&mut self) -> Vec<String> {
        std::mem::take(&mut self.reports)
    }

    /// Whether a frame is wanted.
    pub(crate) fn needs_frame(&self) -> bool {
        self.engine.needs_frame()
            || self.panel.as_ref().is_some_and(View::needs_frame)
            || self.toolbar.needs_frame()
            || self.strip.needs_frame()
            || self.drawn_bubble.as_deref() != self.bubble_text()
            || self.drawn_prompt != self.prompt.as_ref().map(|prompt| prompt.id)
            || self.drawn_hang != self.hang
            || !self.dialog_drawn
    }

    /// Whether a bar shows over the top of the page: the page
    /// unresponsive bar or the permission prompt's.
    fn bar_shown(&self) -> bool {
        self.hang || self.prompt.is_some()
    }

    /// The permission prompt shown, if any (M33.4).
    #[cfg(test)]
    pub(crate) fn prompt(&self) -> Option<&PermissionPrompt> {
        self.prompt.as_ref()
    }

    /// When a frame is next wanted, on the clock the frames are drawn
    /// by, when none is now: the end of an animation's delay (M22.3).
    pub(crate) fn next_frame_at(&self) -> Option<Duration> {
        earliest(
            self.engine.next_frame_at(),
            self.panel.as_ref().and_then(View::next_frame_at),
        )
    }

    /// When the page's next task is due, on the same clock (M26): its
    /// next timer.
    pub(crate) fn next_task_at(&self) -> Option<Duration> {
        let mut at = earliest(
            self.engine.next_task_at(),
            self.panel.as_ref().and_then(View::next_task_at),
        );
        // The hidden tabs' too (M37).
        for parked in self.tabs.iter().flatten() {
            for view in parked.view.iter().chain(&parked.panel) {
                at = earliest(at, view.next_task_at());
            }
        }
        at
    }

    /// The page's tasks that are due run (M26): what its scripts wrote
    /// to the console is printed, and what they changed shows.
    pub(crate) fn tick(&mut self) {
        // The hidden tabs' tasks (M37), their timers held back as an
        // occluded window's are.
        for parked in self.tabs.iter_mut().flatten() {
            if let Some(view) = &mut parked.view
                && view.next_task_at().is_some()
            {
                view.run_tasks();
                print_console(view.as_mut());
            }
        }
        let panel = self
            .panel
            .as_ref()
            .is_some_and(|panel| panel.next_task_at().is_some());
        if self.engine.next_task_at().is_none() && !panel {
            return;
        }
        self.engine.run_tasks();
        self.console();
        if let Some(panel) = &mut self.panel {
            panel.run_tasks();
            print_panel_console(panel);
        }
        self.sync();
    }

    /// The window is hidden, covered or minimized, or shown again (M26):
    /// the page hears it, and what its scripts wrote is printed.
    pub(crate) fn set_hidden(&mut self, hidden: bool) {
        self.hidden = hidden;
        self.engine.set_hidden(hidden);
        if let Some(panel) = &mut self.panel {
            panel.set_hidden(hidden);
        }
        self.console();
        self.sync();
    }

    /// The window has a new size, in device pixels: the page's viewport,
    /// under the toolbar, has too, as a page loading before the next
    /// frame reads it (M25).
    pub(crate) fn resized(&mut self, width: u32, height: u32) {
        let css = |v: u32| (v as f32 / self.scale).round() as u32;
        self.size = (css(width), css(height));
        self.device = (width, height);
        self.place_views();
    }

    /// The window's scale factor changed (M32.4): the page is drawn under
    /// it, its viewport and the pointer taken in CSS pixels by it.
    pub(crate) fn set_scale(&mut self, scale: f32, width: u32, height: u32) {
        if !(scale.is_finite() && scale > 0.0) {
            return;
        }
        self.engine.set_scale_factor(scale);
        self.scale = self.engine.scale_factor();
        if let Some(panel) = &mut self.panel {
            panel.set_scale_factor(scale);
        }
        for parked in self.tabs.iter_mut().flatten() {
            for view in parked.view.iter_mut().chain(&mut parked.panel) {
                view.set_scale_factor(scale);
            }
        }
        self.resized(width, height);
    }

    // ---- Journeys (2026-11-27) ---------------------------------------

    /// The tab shown goes to `url`, as the address bar takes one.
    pub(crate) fn journey_navigate(&mut self, url: &str) {
        if let Ok(url) = Url::parse(url) {
            self.engine.navigate(url);
            self.sync();
        }
    }

    /// Asks the page shown `expression`'s value as JSON, as request `id`.
    pub(crate) fn journey_ask(&mut self, id: u64, expression: &str) {
        let request = ::devtools::Json::object([
            ("id", ::devtools::Json::from(id as f64)),
            ("method", ::devtools::Json::from("console.evaluate")),
            (
                "params",
                ::devtools::Json::object([(
                    "expression",
                    ::devtools::Json::from(format!("JSON.stringify({expression})")),
                )]),
            ),
        ]);
        self.engine.inspect(request.write());
    }

    /// The page's answers to a journey's requests: each request's value,
    /// or why there is none.
    pub(crate) fn journey_answers(&mut self) -> Vec<(u64, Result<::devtools::Json, String>)> {
        let mut out = Vec::new();
        for message in self.engine.take_inspected() {
            let Ok(answer) = ::devtools::Json::parse(&message) else {
                continue;
            };
            let Some(id) = answer.get("id").and_then(::devtools::Json::as_u64) else {
                continue;
            };
            if id < crate::journey::JOURNEY_IDS {
                continue;
            }
            // The console's answer is its preview, under `result` again.
            let result = answer
                .get("result")
                .map(|result| result.get("result").unwrap_or(result));
            let value = match result {
                Some(result) => match result.get("value").and_then(::devtools::Json::as_str) {
                    Some(text) => ::devtools::Json::parse(text).map_err(|e| e.to_string()),
                    None if result.get("type").and_then(::devtools::Json::as_str)
                        == Some("undefined") =>
                    {
                        Ok(::devtools::Json::Null)
                    }
                    None => Err(result.write()),
                },
                None => Err(answer
                    .get("error")
                    .map_or_else(|| "no answer".to_owned(), ::devtools::Json::write)),
            };
            out.push((id, value));
        }
        out
    }

    /// Where the page's viewport begins in the window, in CSS pixels down.
    pub(crate) fn page_top(&self) -> f32 {
        TOP
    }

    /// The shown tab's requests so far, by its network log; -1 without one.
    pub(crate) fn journey_requests(&self) -> f64 {
        self.engine
            .network_log()
            .and_then(|log| {
                log.sweep_summary()
                    .get("requests")
                    .and_then(::devtools::Json::as_f64)
            })
            .unwrap_or(-1.0)
    }

    /// The page's console errors since the window opened.
    pub(crate) fn journey_errors(&self) -> Vec<String> {
        self.router.errors()
    }

    /// The window's scale factor.
    pub(crate) fn scale(&self) -> f32 {
        self.scale
    }

    /// The user's preferences, as the shell now reads them (M20.3).
    pub(crate) fn set_preferences(&mut self, preferences: Preferences) {
        // The system's, which the appearance setting may override (M37).
        self.base_preferences = Some(preferences);
        let preferences = self.appearance(preferences);
        self.toolbar.set_colors(match preferences.color_scheme {
            engine::ColorScheme::Dark => ui::toolbar::DARK,
            engine::ColorScheme::Light => ui::toolbar::LIGHT,
        });
        self.strip.set_colors(match preferences.color_scheme {
            engine::ColorScheme::Dark => ui::tabs::DARK,
            engine::ColorScheme::Light => ui::tabs::LIGHT,
        });
        self.preferences = Some(preferences);
        if let Some(panel) = &mut self.panel {
            panel.set_preferences(preferences);
        }
        for parked in self.tabs.iter_mut().flatten() {
            for view in parked.view.iter_mut().chain(&mut parked.panel) {
                view.set_preferences(preferences);
            }
        }
        self.engine.set_preferences(preferences);
    }

    /// The modifier keys held changed.
    pub(crate) fn modifiers(&mut self, mods: Modifiers) {
        self.mods = mods;
        self.engine.set_modifiers(engine::Modifiers {
            shift: mods.shift,
            ctrl: mods.ctrl,
            alt: mods.alt,
            meta: mods.logo,
        });
    }

    /// A key pressed, with the text it types, as the tests press them:
    /// the page hears of it by its name.
    #[cfg(test)]
    pub(crate) fn key(&mut self, key: Key, text: Option<&str>) {
        let name = match &key {
            Key::Enter => "Enter",
            Key::Escape => "Escape",
            Key::Backspace => "Backspace",
            Key::Delete => "Delete",
            Key::Insert => "Insert",
            Key::Left => "ArrowLeft",
            Key::Right => "ArrowRight",
            Key::Up => "ArrowUp",
            Key::Down => "ArrowDown",
            Key::Home => "Home",
            Key::End => "End",
            Key::PageUp => "PageUp",
            Key::PageDown => "PageDown",
            Key::Space => " ",
            Key::Tab => "Tab",
            Key::F4 => "F4",
            Key::F5 => "F5",
            Key::F6 => "F6",
            Key::F12 => "F12",
            Key::Char(c) => c.as_str(),
            Key::Other => "Unidentified",
        };
        let mut page = engine::Key::new(name, "");
        page.text = text.map(str::to_owned);
        self.key_down(Some(key), page);
    }

    /// A key pressed: `key` as the browser's keys have it, none for a
    /// modifier key, and `page` as the page hears of it (M26.6). The
    /// browser's shortcuts come first; then the field's keys, or the
    /// page's, which may hand the keyboard back to the field.
    pub(crate) fn key_down(&mut self, key: Option<Key>, page: engine::Key) {
        if self.composing {
            return;
        }
        self.notice = None;
        let in_field = self.focus() == Focus::Field;
        // A page's dialog takes the keys the field has not got (D43).
        if self.dialog.is_some() && !in_field {
            self.dialog_key(key, page);
            self.sync();
            return;
        }
        // An open list takes every key (M26.8).
        let popup = match (self.focus(), &self.panel) {
            (Focus::Panel, Some(panel)) => panel.popup_open(),
            _ => self.engine.popup_open(),
        };
        let shortcut = key
            .as_ref()
            .filter(|_| in_field || !popup)
            .and_then(|key| keys::shortcut(key, self.mods, self.platform, in_field));
        match shortcut {
            Some(shortcut) => self.shortcut(shortcut),
            None if in_field => {
                if keys::types_text(self.mods, self.platform)
                    && let Some(text) = page.text.as_deref()
                {
                    self.insert(text);
                }
            }
            None => {
                if self.keyed().key_down(&page) == engine::KeyOutcome::FocusLeft {
                    self.toolbar.focus();
                }
            }
        }
        self.sync();
    }

    /// A key while the page's dialog is open (D43): Enter is OK, Escape
    /// Cancel, and `prompt()`'s field takes the editing keys and the text;
    /// the browser's other shortcuts are as ever.
    fn dialog_key(&mut self, key: Option<Key>, page: engine::Key) {
        let shortcut = key
            .as_ref()
            .and_then(|key| keys::shortcut(key, self.mods, self.platform, true));
        match shortcut {
            Some(Shortcut::Enter) => self.answer_dialog(true),
            Some(Shortcut::Escape) => self.answer_dialog(false),
            Some(Shortcut::Edit(edit)) => {
                self.dialog_sheet.command(edit);
                self.dialog_drawn = false;
            }
            Some(Shortcut::Paste) => match self.clipboard.get() {
                Ok(text) => {
                    self.dialog_sheet.insert(&text);
                    self.dialog_drawn = false;
                }
                Err(error) => self.notice = Some(clipboard_notice(&error)),
            },
            Some(Shortcut::Copy | Shortcut::Cut | Shortcut::ToPage) => {}
            Some(shortcut) => self.shortcut(shortcut),
            None => {
                if keys::types_text(self.mods, self.platform)
                    && let Some(text) = page.text.as_deref()
                {
                    self.dialog_sheet.insert(text);
                    self.dialog_drawn = false;
                }
            }
        }
    }

    /// Answers the page's dialog: OK, with what `prompt()`'s field holds,
    /// or Cancel.
    fn answer_dialog(&mut self, ok: bool) {
        let Some(id) = self.dialog_sheet.id() else {
            return;
        };
        let answer = ok.then(|| self.dialog_sheet.value().unwrap_or_default().to_owned());
        self.engine.answer_dialog(id, answer);
        self.dialog_sheet.close();
        self.dialog = None;
        self.dialog_drawn = false;
    }

    /// The view the keys go to when the field has not got them: the
    /// DevTools panel when it has the keyboard, else the page.
    fn keyed(&mut self) -> &mut V {
        match (self.focus(), &mut self.panel) {
            (Focus::Panel, Some(panel)) => panel,
            _ => &mut self.engine,
        }
    }

    /// A key released: the page's, while it has the keyboard (M26.6).
    pub(crate) fn key_up(&mut self, page: engine::Key) {
        if self.composing || self.focus() == Focus::Field || self.dialog.is_some() {
            return;
        }
        self.keyed().key_up(&page);
        self.sync();
    }

    /// The window gained the system's focus, or lost it (M26.6).
    pub(crate) fn set_window_focus(&mut self, focused: bool) {
        self.window_focused = focused;
        self.sync();
    }

    /// An input method's text being composed: while there is some, the
    /// keys are the input method's.
    pub(crate) fn preedit(&mut self, text: &str) {
        self.composing = !text.is_empty();
    }

    /// Text an input method committed, inserted as typed text is.
    pub(crate) fn commit(&mut self, text: &str) {
        self.composing = false;
        self.notice = None;
        if self.focus() == Focus::Field {
            self.insert(text);
        } else if self.dialog.is_some() {
            self.dialog_sheet.insert(text);
            self.dialog_drawn = false;
        } else {
            // Into the page's text control focused, if any (M26.8), or
            // the panel's.
            self.keyed().insert_text(text);
        }
        self.sync();
    }

    /// The pointer moved to `(x, y)` in the window, in device pixels.
    pub(crate) fn pointer_moved(&mut self, x: f32, y: f32) {
        let (x, y) = (x / self.scale, y / self.scale);
        self.pointer = (x, y);
        self.inside = true;
        if let Some(Held::Thumb(grab)) = self.held {
            self.drag_thumb(grab);
        }
        if let Some(Held::ThumbAcross(grab)) = self.held {
            self.drag_thumb_across(grab);
        }
        // The strip, while the pointer is over it or a tab is held there
        // (M37): a tab dragged moves.
        if y < STRIP || matches!(self.held, Some(Held::Strip)) {
            if let Some(StripAction::Move { from, to }) = self.strip.pointer_moved(x, y) {
                self.move_tab(from, to);
            }
        } else {
            self.strip.pointer_left();
        }
        self.toolbar.pointer_moved(x, y - STRIP);
        self.refresh_hover();
    }

    /// The pointer left the window.
    pub(crate) fn pointer_left(&mut self) {
        self.inside = false;
        self.toolbar.pointer_left();
        self.strip.pointer_left();
        self.hover = None;
        self.engine.pointer_leave();
        if let Some(panel) = &mut self.panel {
            panel.pointer_leave();
        }
    }

    /// A mouse button pressed, at `at` on the shell's clock.
    pub(crate) fn press(&mut self, button: Button, at: Duration) {
        self.notice = None;
        let (x, y) = self.pointer;
        match button {
            Button::Left => self.press_left(at),
            // On the strip, the middle button closes the tab it is
            // released on (M37).
            Button::Middle if self.inside && y < STRIP => {
                self.strip.press(x, y, true);
                self.strip_middle = true;
            }
            Button::Middle => self.press_page(engine::Button::Auxiliary, 1),
            Button::Right => self.press_page(engine::Button::Secondary, 1),
            Button::Back => self.engine.go_back(),
            Button::Forward => self.engine.go_forward(),
            Button::Other => {}
        }
        self.sync();
    }

    /// A mouse button released: a press and a release of the left
    /// button on the same button of the toolbar are a click; one on the
    /// page is the page's (M26.5), which follows a link clicked.
    pub(crate) fn release(&mut self, button: Button) {
        let (x, y) = self.pointer;
        let other = match button {
            Button::Left => None,
            Button::Middle => Some(engine::Button::Auxiliary),
            Button::Right => Some(engine::Button::Secondary),
            Button::Back | Button::Forward | Button::Other => return,
        };
        if button == Button::Middle && std::mem::take(&mut self.strip_middle) {
            if let Some(action) = self.strip.release(x, y) {
                self.strip_act(action);
            }
            self.sync();
            return;
        }
        if let Some(other) = other {
            return match self.in_panel(y) {
                true => self.release_panel(other, 1),
                false => self.release_page(other, 1),
            };
        }
        match self.held.take() {
            Some(Held::Strip) => {
                if let Some(action) = self.strip.release(x, y) {
                    self.strip_act(action);
                }
            }
            Some(Held::Toolbar) => {
                if let Some(action) = self.toolbar.release(x, y - STRIP) {
                    self.act(action);
                }
            }
            Some(Held::Page) => {
                let count = self.last_press.as_ref().map_or(1, |press| press.count);
                self.release_page(engine::Button::Primary, count);
                return;
            }
            Some(Held::Panel) => {
                let count = self.last_press.as_ref().map_or(1, |press| press.count);
                self.release_panel(engine::Button::Primary, count);
                return;
            }
            // The thumb let go: the page snaps where it was dragged to.
            Some(Held::Thumb(_)) => self.engine.hold_scrollbar(false),
            Some(Held::ThumbAcross(_) | Held::Track) | None => {}
        }
        self.sync();
        self.refresh_hover();
    }

    /// A button other than the left pressed over the page: the page's.
    fn press_page(&mut self, button: engine::Button, count: u32) {
        let (x, y) = self.pointer;
        if self.dialog.is_some() && !self.in_panel(y) {
            return;
        }
        if self.inside && self.in_panel(y) {
            let top = self.panel_top();
            if let Some(panel) = &mut self.panel {
                panel.pointer_down(x, y - top, button, count);
            }
        } else if self.inside && y >= TOP {
            self.engine.pointer_down(x, y - TOP, button, count);
        }
    }

    /// A button released over the DevTools panel, or after a press on
    /// it (M36): the panel's.
    fn release_panel(&mut self, button: engine::Button, count: u32) {
        let (x, y) = self.pointer;
        let top = self.panel_top();
        if let Some(panel) = &mut self.panel {
            panel.pointer_up(x, (y - top).max(0.0), button, count);
        }
        self.sync();
        self.refresh_hover();
    }

    /// A button released over the page, or after a press on it: the
    /// page's, its click followed by what it did.
    fn release_page(&mut self, button: engine::Button, count: u32) {
        let (x, y) = self.pointer;
        self.engine.pointer_up(x, (y - TOP).max(0.0), button, count);
        self.sync();
        self.refresh_hover();
    }

    /// The wheel turned by `dx` pixels across, positive right, and `dy`
    /// down; with Shift held, a turn down scrolls across, as in the
    /// reference browser.
    pub(crate) fn wheel_both(&mut self, dx: f32, dy: f32) {
        let (dx, dy) = if self.mods.shift && dx == 0.0 {
            (dy, 0.0)
        } else {
            (dx, dy)
        };
        if dy != 0.0 {
            self.wheel(dy);
        }
        if dx != 0.0 {
            self.notice = None;
            let (x, y) = self.pointer;
            if y >= TOP && !self.in_panel(y) {
                self.engine.wheel_across(x, y - TOP, dx);
            }
            self.refresh_hover();
        }
    }

    /// The wheel turned by `dy` pixels, positive down: the page scrolls
    /// at the pointer, so a scroll container under it takes it first.
    pub(crate) fn wheel(&mut self, dy: f32) {
        self.notice = None;
        let (x, y) = self.pointer;
        if y < STRIP {
            self.strip.wheel(dy);
        } else if self.in_panel(y) {
            let top = self.panel_top();
            if let Some(panel) = &mut self.panel {
                panel.wheel(x, y - top, dy);
            }
        } else if y >= TOP {
            self.engine.wheel(x, y - TOP, dy);
        }
        self.refresh_hover();
    }

    /// A fetch finished: the engine takes what arrived, and what the
    /// page's scripts wrote to its console is printed.
    pub(crate) fn network(&mut self) {
        // The hidden tabs take what arrived for them too (M37).
        for parked in self.tabs.iter_mut().flatten() {
            if let Some(view) = &mut parked.view {
                view.poll_network();
                print_console(view.as_mut());
            }
            if let Some(panel) = &mut parked.panel {
                panel.poll_network();
                print_panel_console(panel.as_mut());
            }
        }
        self.cap_renderers();
        self.engine.poll_network();
        self.console();
        if let Some(panel) = &mut self.panel {
            panel.poll_network();
            print_panel_console(panel);
        }
        if let Some(start) = self.start.take() {
            if let LoadState::Failed(error) = self.engine.load_state() {
                self.reports.push(format!("{start}: {error}"));
            } else if let Some(encoding) = self.engine.undecodable_encoding() {
                self.reports.push(format!(
                    "{start} is in {encoding}, which this version cannot decode; it is shown as \
                     UTF-8"
                ));
            }
        }
        self.sync();
        self.refresh_hover();
    }

    /// Draws the window, `width` by `height`, for `time`, into `out` as
    /// 0RGB pixels: the toolbar, the page under it, and the status
    /// bubble over the page.
    pub(crate) fn draw(&mut self, width: u32, height: u32, time: FrameTime, out: &mut [u32]) {
        self.paint(width, height, time, out, false);
        self.window_stale = true;
    }

    /// Draws a frame into the window's buffer `out`, which holds the
    /// window's last frame unless `fresh` (a buffer new or resized), and
    /// says what to present (2026-12-09: a 1 Hz clock had its whole
    /// window converted and presented at each tick). The strip and the
    /// toolbar are drawn when they changed, the page where its view says
    /// its frame changed; the whole frame when anything else is over the
    /// page or was, when the page's view cannot say, or when a frame was
    /// drawn elsewhere since.
    pub(crate) fn draw_window(
        &mut self,
        width: u32,
        height: u32,
        time: FrameTime,
        out: &mut [u32],
        fresh: bool,
    ) -> Damage {
        // Taken on every frame: a fresh one, full anyway, ends it too.
        let stale = std::mem::take(&mut self.window_stale);
        let partial = !fresh && !stale;
        match self.paint(width, height, time, out, partial) {
            Some(rects) => Damage::Rects(rects),
            None => Damage::All,
        }
    }

    /// Paints the window's frame into `out`: when `partial` can stand, the
    /// parts that changed alone, their rectangles `[x, y, width, height]`
    /// given back; else all of it, and `None`.
    fn paint(
        &mut self,
        width: u32,
        height: u32,
        time: FrameTime,
        out: &mut [u32],
        partial: bool,
    ) -> Option<Vec<[u32; 4]>> {
        let w = width as usize;
        if out.len() < w * height as usize {
            return Some(Vec::new());
        }
        let overlays = self.hang
            || self.prompt.is_some()
            || self.dialog_sheet.height() > 0
            || self.bubble_text().is_some()
            || self.panel.is_some();
        let partial = partial && !overlays && !self.overlaid && self.device == (width, height);
        self.overlaid = overlays;
        let mut rects = Vec::new();
        let css = |v: u32| (v as f32 / self.scale).round() as u32;
        self.size = (css(width), css(height));
        self.device = (width, height);
        let (bar_rows, page_height, panel_rows) = self.rows(height);
        let bar_rows = bar_rows as usize;
        // The strip, then the toolbar (M37).
        let strip_rows = (ui::rows(ui::tabs::HEIGHT, self.scale) as usize).min(bar_rows);
        if !partial || self.strip.needs_frame() {
            let strip = self.strip.frame(width, self.scale);
            put(&strip[..strip_rows * w * 4], &mut out[..strip_rows * w]);
            rects.push([0, 0, width, strip_rows as u32]);
        }
        let toolbar_rows = bar_rows - strip_rows;
        if !partial || self.toolbar.needs_frame() {
            let bar = self.toolbar.frame(width, self.scale);
            put(
                &bar[..toolbar_rows * w * 4],
                &mut out[strip_rows * w..bar_rows * w],
            );
            rects.push([0, strip_rows as u32, width, toolbar_rows as u32]);
        }
        if page_height > 0 {
            let (page, damage) = self.engine.frame_with_damage(width, page_height, time);
            #[cfg(test)]
            {
                self.view_damage = damage.clone();
            }
            self.page_hovered = None;
            // Past the engine's frame cap, the last frame stays shown.
            if page.len() == w * page_height as usize * 4 {
                match damage.filter(|_| partial) {
                    Some(rows) => {
                        for (from, to) in rows {
                            let (from, to) = (from.min(page_height), to.min(page_height));
                            if from >= to {
                                continue;
                            }
                            let (a, b) = (from as usize, to as usize);
                            put(
                                &page[a * w * 4..b * w * 4],
                                &mut out[(bar_rows + a) * w..(bar_rows + b) * w],
                            );
                            rects.push([0, bar_rows as u32 + from, width, to - from]);
                        }
                    }
                    None => {
                        put(page, &mut out[bar_rows * w..]);
                        rects.push([0, bar_rows as u32, width, page_height]);
                    }
                }
            }
            // A scroll moves the page under a pointer that stays.
            self.refresh_hover();
            // What the frame's animation callbacks wrote (M30), printed
            // as a task's is.
            self.console();
        }
        // The DevTools panel under the page (M36).
        if let Some(panel) = &mut self.panel
            && panel_rows > 0
        {
            let pixels = panel.frame_at(width, panel_rows, time);
            if pixels.len() == w * panel_rows as usize * 4 {
                let at = (bar_rows + page_height as usize) * w;
                put(pixels, &mut out[at..]);
            }
            print_panel_console(panel);
        }
        // The permission prompt over the top of the page (M33.4).
        self.drawn_prompt = self.prompt.as_ref().map(|prompt| prompt.id);
        self.drawn_hang = self.hang;
        let prompt_rows = ui::rows(ui::prompt::HEIGHT, self.scale) as usize;
        if self.hang && page_height as usize >= prompt_rows {
            let pixels = self.prompt_bar.frame_labelled(
                ui::prompt::UNRESPONSIVE,
                ui::prompt::UNRESPONSIVE_BUTTONS,
                width,
                self.scale,
            );
            let rows = bar_rows * w..(bar_rows + prompt_rows) * w;
            put(&pixels[..prompt_rows * w * 4], &mut out[rows]);
        } else if let Some(prompt) = &self.prompt
            && page_height as usize >= prompt_rows
        {
            let pixels = self.prompt_bar.frame(&prompt.text(), width, self.scale);
            let rows = bar_rows * w..(bar_rows + prompt_rows) * w;
            put(&pixels[..prompt_rows * w * 4], &mut out[rows]);
        }
        // The page's dialog over the top of the page, under the prompt
        // (D43).
        self.dialog_drawn = true;
        let dialog_rows = ui::rows(self.dialog_sheet.height(), self.scale) as usize;
        let above = if self.bar_shown() { prompt_rows } else { 0 };
        if dialog_rows > 0 && page_height as usize >= above + dialog_rows {
            let pixels = self.dialog_sheet.frame(width, self.scale);
            let top = bar_rows + above;
            let rows = top * w..(top + dialog_rows) * w;
            put(&pixels[..dialog_rows * w * 4], &mut out[rows]);
        }
        self.drawn_bubble = self.bubble_text().map(str::to_owned);
        let bubble_rows = ui::rows(ui::status::HEIGHT, self.scale);
        if let Some(text) = &self.drawn_bubble
            && page_height >= bubble_rows
            && let Some((bubble_w, pixels)) = self.bubble.frame(text, width / 2, self.scale)
        {
            // At the page's bottom, above the panel.
            let bottom = bar_rows as u32 + page_height;
            let (bubble_w, top) = (bubble_w as usize, (bottom - bubble_rows) as usize);
            for (row, line) in pixels.chunks_exact(bubble_w * 4).enumerate() {
                let at = (top + row) * w;
                put(line, &mut out[at..at + bubble_w]);
            }
        }
        partial.then_some(rects)
    }

    /// Draws ahead until `until`, once a frame is presented: the tiles
    /// the next frames of a scroll will show (M19.4).
    pub(crate) fn draw_ahead(&mut self, until: Instant) {
        self.engine.draw_ahead(until);
    }

    /// Carries out what a key asks for.
    fn shortcut(&mut self, shortcut: Shortcut) {
        let in_field = self.focus() == Focus::Field;
        match shortcut {
            Shortcut::FocusField => self.toolbar.focus(),
            Shortcut::Back => self.engine.go_back(),
            Shortcut::Forward => self.engine.go_forward(),
            Shortcut::Reload => self.engine.reload(),
            Shortcut::HardReload => self.engine.reload_bypassing_cache(),
            Shortcut::Escape if in_field => {
                self.toolbar.escape();
            }
            // Escape dismisses a prompt (M33.4), or else stops a load.
            Shortcut::Escape => {
                if let Some(prompt) = &self.prompt {
                    self.engine.answer_prompt(prompt.id, None);
                } else if *self.engine.load_state() == LoadState::Loading {
                    self.engine.stop();
                }
            }
            Shortcut::Copy if in_field => {
                if let Some(text) = self.toolbar.selected() {
                    self.copy(&text);
                }
            }
            Shortcut::Cut if in_field => {
                // The text leaves the field only once the clipboard
                // has it.
                if let Some(text) = self.toolbar.selected()
                    && self.copy(&text)
                {
                    self.toolbar.cut();
                }
            }
            Shortcut::Paste if in_field => match self.clipboard.get() {
                Ok(text) => self.insert(&text),
                Err(error) => self.notice = Some(clipboard_notice(&error)),
            },
            // The page's text control focused, if any (M26.8), or the
            // panel's.
            Shortcut::Copy => {
                if let Some(text) = self.keyed().copy() {
                    self.copy(&text);
                }
            }
            Shortcut::Cut => {
                // The text leaves the control only once the clipboard
                // has it.
                if let Some(text) = self.keyed().copy_to_cut()
                    && self.copy(&text)
                {
                    self.keyed().cut();
                }
            }
            Shortcut::Paste => {
                if self.keyed().can_paste() {
                    match self.clipboard.get() {
                        Ok(text) => {
                            self.keyed().paste(&text);
                        }
                        Err(error) => self.notice = Some(clipboard_notice(&error)),
                    }
                }
            }
            Shortcut::Enter => {
                if let Some(action) = self.toolbar.enter() {
                    self.act(action);
                }
            }
            Shortcut::Edit(edit) => self.toolbar.command(edit),
            Shortcut::ToPage => {
                self.toolbar.blur();
                self.panel_keys = false;
                self.sync_window_focus();
                self.engine.focus_next(self.mods.shift);
            }
            Shortcut::DevTools => self.toggle_devtools(),
            Shortcut::NewTab => {
                self.new_tab(None, true);
            }
            Shortcut::CloseTab => self.close_tab(self.active),
            Shortcut::NextTab => self.switch_to((self.active + 1) % self.tabs.len()),
            Shortcut::PreviousTab => {
                self.switch_to((self.active + self.tabs.len() - 1) % self.tabs.len());
            }
            Shortcut::SelectTab(index) => self.switch_to(index.min(self.tabs.len() - 1)),
            Shortcut::LastTab => self.switch_to(self.tabs.len() - 1),
            Shortcut::ReopenTab => self.reopen_tab(),
            Shortcut::Downloads => self.show_downloads(),
            // The windows (M37).
            Shortcut::NewWindow => self.window_requests.push(WindowRequest::New),
            Shortcut::PrivateWindow => self.window_requests.push(WindowRequest::Private),
            Shortcut::CloseWindow => self.close_window(),
        }
    }

    /// Carries out what the tab strip asks for (M37).
    fn strip_act(&mut self, action: StripAction) {
        match action {
            StripAction::Select(index) => self.switch_to(index),
            StripAction::Close(index) => self.close_tab(index),
            StripAction::New => {
                self.new_tab(None, true);
            }
            StripAction::Move { from, to } => self.move_tab(from, to),
        }
    }

    /// Carries out what the toolbar asks for.
    fn act(&mut self, action: Action) {
        match action {
            Action::Back => self.engine.go_back(),
            Action::Forward => self.engine.go_forward(),
            Action::Reload => self.engine.reload(),
            Action::Stop => self.engine.stop(),
            Action::Navigate(text) => match address::parse(&text) {
                Address::Url(url) => self.engine.navigate(url),
                // What is no address is searched for (M37).
                Address::NotAnAddress => {
                    let search = self.context.settings().search;
                    self.engine.navigate(search.url_for(&text));
                }
                refused => {
                    // The field keeps the text, and the keyboard.
                    self.toolbar.keep_editing();
                    self.notice = refused.notice();
                }
            },
        }
    }

    /// Puts `text` on the clipboard: whether it took it.
    fn copy(&mut self, text: &str) -> bool {
        match self.clipboard.set(text) {
            Ok(()) => true,
            Err(error) => {
                self.notice = Some(clipboard_notice(&error));
                false
            }
        }
    }

    /// Inserts `text` into the field, or says why it did not.
    fn insert(&mut self, text: &str) {
        if self.toolbar.insert(text) == Err(TooLong) {
            self.notice = Some(format!(
                "The address field holds at most {} bytes, so the text was not put in",
                ui::field::MAX_LEN
            ));
        }
    }

    /// A page's scroll: the page's height less a line, so a line of
    /// context stays.
    fn page_step(&self) -> f32 {
        let bottom = match self.panel {
            Some(_) => self.panel_top(),
            None => self.size.1 as f32,
        };
        let height = bottom - TOP;
        (height - LINE_PX).max(LINE_PX)
    }

    /// The left button pressed: on the toolbar, it is the toolbar's; on
    /// the page, which takes the keyboard, it grabs the scrollbar's
    /// thumb, jumps a page from its track, or notes the link under it.
    fn press_left(&mut self, at: Duration) {
        let (x, y) = self.pointer;
        let count = match &self.last_press {
            Some(last)
                if at.saturating_sub(last.at) <= MULTI_CLICK_TIME
                    && (x - last.x).abs() <= MULTI_CLICK_DISTANCE
                    && (y - last.y).abs() <= MULTI_CLICK_DISTANCE =>
            {
                (last.count + 1).min(3)
            }
            _ => 1,
        };
        self.last_press = Some(Press { at, x, y, count });
        // A tab pressed is shown at once (M37).
        if y < STRIP {
            if let Some(action) = self.strip.press(x, y, false) {
                self.strip_act(action);
            }
            self.held = Some(Held::Strip);
            return;
        }
        if y < TOP {
            self.toolbar.press(x, y - STRIP, count, self.mods.shift);
            self.held = Some(Held::Toolbar);
            return;
        }
        // The DevTools panel takes the press, and the keyboard (M36).
        if self.in_panel(y) {
            self.toolbar.blur();
            self.panel_keys = true;
            self.sync_window_focus();
            let top = self.panel_top();
            if let Some(panel) = &mut self.panel {
                panel.pointer_down(x, y - top, engine::Button::Primary, count);
            }
            self.held = Some(Held::Panel);
            return;
        }
        // The page's dialog, under the prompt's bar: its buttons answer
        // it, and the page under it takes no press (D43).
        if self.dialog.is_some() {
            self.toolbar.blur();
            let above = if self.bar_shown() {
                ui::prompt::HEIGHT as f32
            } else {
                0.0
            };
            let width = self.size.0 as f32;
            match self.dialog_sheet.part_at(width, x, y - TOP - above) {
                Some(ui::DialogPart::Ok) => self.answer_dialog(true),
                Some(ui::DialogPart::Cancel) => self.answer_dialog(false),
                _ => {}
            }
            if !self.bar_shown() || y >= TOP + above {
                return;
            }
        }
        // The page unresponsive bar, over the page: "Wait" gives it its
        // time again, "Exit page" ends its renderer.
        if self.hang && y < TOP + ui::prompt::HEIGHT as f32 {
            let width = self.size.0 as f32;
            match PromptBar::choice_at(width, x, y - TOP) {
                Some(Choice::Allow) => self.engine.wait_unresponsive(),
                Some(Choice::Block) => self.engine.exit_unresponsive(),
                None => {}
            }
            return;
        }
        // The prompt's bar, over the page (M33.4): its buttons answer it.
        if let Some(prompt) = &self.prompt
            && y < TOP + ui::prompt::HEIGHT as f32
        {
            let width = self.size.0 as f32;
            if let Some(choice) = PromptBar::choice_at(width, x, y - TOP) {
                self.engine
                    .answer_prompt(prompt.id, Some(choice == Choice::Allow));
            }
            return;
        }
        self.toolbar.blur();
        self.panel_keys = false;
        self.sync_window_focus();
        let y = y - TOP;
        let page = self.page_step();
        if let Some(bar) = self.engine.scrollbar_across()
            && bar.contains(x, y)
        {
            self.held = Some(if bar.thumb_contains(x, y) {
                Held::ThumbAcross(x - bar.thumb_x)
            } else {
                let across = (bar.w - LINE_PX).max(LINE_PX);
                self.engine
                    .scroll_across_by(if x < bar.thumb_x { -across } else { across });
                Held::Track
            });
            return;
        }
        if let Some(bar) = self.engine.scrollbar()
            && bar.contains(x, y)
        {
            self.held = Some(if bar.thumb_contains(x, y) {
                // Taken, the page is not snapped until it is let go.
                self.engine.hold_scrollbar(true);
                Held::Thumb(y - bar.thumb_y)
            } else {
                self.engine
                    .scroll_by(if y < bar.thumb_y { -page } else { page });
                Held::Track
            });
            return;
        }
        // The page takes the press (M26.5).
        self.engine
            .pointer_down(x, y, engine::Button::Primary, count);
        self.held = Some(Held::Page);
    }

    /// The pointer moved with the thumb held: the thumb follows it.
    fn drag_thumb(&mut self, grab: f32) {
        let y = self.pointer.1 - TOP;
        if let Some(bar) = self.engine.scrollbar() {
            let travel = bar.h - bar.thumb_h;
            if travel > 0.0 {
                self.engine.scroll_to_fraction((y - grab) / travel);
            }
        }
    }

    /// The pointer moved with the thumb across held: it follows.
    fn drag_thumb_across(&mut self, grab: f32) {
        let x = self.pointer.0;
        if let Some(bar) = self.engine.scrollbar_across() {
            let travel = bar.w - bar.thumb_w;
            if travel > 0.0 {
                self.engine.scroll_x_to_fraction((x - grab) / travel);
            }
        }
    }

    /// Finds the link under the pointer, if it is over the page and not
    /// over the scrollbar, nor dragging on the toolbar or the thumb.
    fn refresh_hover(&mut self) {
        let (x, y) = self.pointer;
        let free = !matches!(
            self.held,
            Some(Held::Strip | Held::Toolbar | Held::Thumb(_) | Held::ThumbAcross(_))
        );
        self.hover = None;
        self.cursor = engine::Cursor::Default;
        self.panel_cursor = engine::Cursor::Default;
        // The panel has the pointer over it, or while a press on it is
        // held (M36).
        let to_panel = match self.held {
            Some(Held::Panel) => true,
            Some(Held::Page) => false,
            _ => self.in_panel(y),
        };
        if self.inside && free && to_panel {
            let top = self.panel_top();
            if let Some(panel) = &mut self.panel {
                panel.pointer_move(x, y - top);
                self.panel_cursor = panel.cursor_at(x, y - top);
            }
            self.engine.pointer_leave();
            self.page_hovered = None;
            return;
        }
        if let Some(panel) = &mut self.panel {
            panel.pointer_leave();
        }
        if self.inside && free && y >= TOP {
            let y = y - TOP;
            let on_bar = self
                .engine
                .scrollbar()
                .is_some_and(|bar| bar.contains(x, y))
                || self
                    .engine
                    .scrollbar_across()
                    .is_some_and(|bar| bar.contains(x, y));
            if !on_bar {
                // The page hovers what is under the pointer and says
                // what cursor it is over (M26.4), told only when that may
                // have changed.
                if self.page_hovered != Some((x, y)) {
                    self.engine.pointer_move(x, y);
                    self.page_hovered = Some((x, y));
                    #[cfg(test)]
                    {
                        self.hover_sends += 1;
                    }
                }
                self.hover = self.engine.link_at(x, y);
                self.cursor = self.engine.cursor_at(x, y);
                return;
            }
        }
        self.engine.pointer_leave();
        self.page_hovered = None;
    }

    /// How many moves the page was told of, for the tests.
    #[cfg(test)]
    pub(crate) fn hover_sends(&self) -> u64 {
        self.hover_sends
    }

    /// What the page wrote to its console since this was last called:
    /// printed on the standard error, and kept for the DevTools panel,
    /// which is told of it if it is open (M36).
    fn console(&mut self) {
        let entries = self.engine.take_console();
        for entry in &entries {
            if let Some(line) = console_line(entry) {
                eprintln!("{line}");
            }
        }
        self.router.watch(self.engine.url(), self.panel.as_mut());
        self.router.log(entries, self.panel.as_mut());
    }

    /// Brings the engine and what the window shows of it up to date: the
    /// page's focus, the toolbar, the title, and a notice the engine has.
    fn sync(&mut self) {
        // What a renderer answered since (M34.5): the keyboard's focus left
        // the page, or its selection was copied.
        if self.engine.take_focus_left() {
            self.toolbar.focus();
        }
        if let Some((text, cut)) = self.engine.take_copied()
            && self.copy(&text)
            && cut
        {
            self.engine.cut_copied();
        }
        self.sync_window_focus();
        if let Some(notice) = self.engine.take_notice() {
            self.notice = Some(notice);
        }
        // What the window's downloads say (M37).
        if let Some(downloads) = self.engine.downloads()
            && let Some(notice) = downloads.take_notices().pop()
        {
            self.notice = Some(notice);
        }
        self.prompt = self.engine.permission_prompt();
        self.hang = self.engine.unresponsive() && self.window_focused && self.panel.is_none();
        self.dialog = self.engine.dialog();
        let shown = self.dialog_sheet.id();
        match &self.dialog {
            Some(dialog) if shown != Some(dialog.id) => {
                let kind = match dialog.kind {
                    engine::DialogKind::Alert => ui::DialogKind::Alert,
                    engine::DialogKind::Confirm => ui::DialogKind::Confirm,
                    engine::DialogKind::Prompt => ui::DialogKind::Prompt,
                };
                let origin = match dialog.origin.as_str() {
                    "" => "This page",
                    origin => origin,
                };
                let (message, default) = (&dialog.message, &dialog.default);
                self.dialog_sheet
                    .open(dialog.id, kind, origin, message, default);
                self.dialog_drawn = false;
            }
            None if shown.is_some() => {
                self.dialog_sheet.close();
                self.dialog_drawn = false;
            }
            _ => {}
        }
        let url = self.engine.url().map(|url| url.as_str().to_owned());
        self.toolbar.update(PageState {
            url: url.as_deref(),
            can_go_back: self.engine.can_go_back(),
            can_go_forward: self.engine.can_go_forward(),
            loading: *self.engine.load_state() == LoadState::Loading,
        });
        self.title = ui::window_title(&self.engine.title(), url.as_deref());
        if self.private {
            self.title.push_str(" (Private)");
        }
        // The tabs pages asked for, or asked to close (M37).
        if !self.opening {
            self.opening = true;
            self.open_asked();
            self.opening = false;
        }
        let items = self.tab_items();
        self.strip.update(items, self.active);
        // The DevTools' messages passed on (M36).
        if let Some(panel) = &mut self.panel {
            self.router.route(panel, &mut self.engine);
        }
        // The browser's own page shown answered (M37), and the settings
        // applied when they changed; the tabs kept for the session.
        self.pages.serve(&mut self.engine, &self.context);
        self.window_requests.extend(self.pages.take_requests());
        self.apply_settings();
        self.keep_session();
    }

    /// The page has the system's focus while the window has it and the
    /// field does not (M26.6).
    fn sync_window_focus(&mut self) {
        let focus = self.focus();
        self.engine
            .set_window_focus(self.window_focused && focus == Focus::Page);
        if let Some(panel) = &mut self.panel {
            panel.set_window_focus(self.window_focused && focus == Focus::Panel);
        }
    }
}

/// The shape of the pointer over a view that gives `cursor`.
fn shape_of(cursor: engine::Cursor) -> Shape {
    match cursor {
        engine::Cursor::Default => Shape::Arrow,
        engine::Cursor::Pointer => Shape::Hand,
        engine::Cursor::Text => Shape::Text,
        other => Shape::Page(other),
    }
}

/// The page `settings` start on (M37): `about:mirel`, a blank page, or
/// a page chosen; a session restored starts on the gallery, its tabs
/// opened beside it by the shell.
pub(crate) fn start_url(settings: &engine::settings::Settings) -> Url {
    match &settings.start {
        engine::settings::Start::Blank => blank(),
        engine::settings::Start::Page(url) => Url::parse(url).unwrap_or_else(|_| mirel()),
        engine::settings::Start::Mirel | engine::settings::Start::Restore => mirel(),
    }
}

fn mirel() -> Url {
    Url::parse("about:mirel").expect("about:mirel parses")
}

fn blank() -> Url {
    Url::parse("about:blank").expect("about:blank parses")
}

/// What the command line chose, which the settings do not override
/// (M37): scripts on or off, and whether it named the colour scheme.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Forced {
    pub(crate) scripts: Option<bool>,
    pub(crate) color_scheme: bool,
}

/// What a tab's title is in the strip: the page's title, or its URL
/// while it has none.
fn tab_title(title: &str, url: Option<&Url>) -> String {
    match (title.trim(), url) {
        ("", Some(url)) => url.as_str().to_owned(),
        ("", None) => "New tab".to_owned(),
        (title, _) => title.to_owned(),
    }
}

/// The index of the tab least recently shown of those `shown` gives a
/// time for: the one to discard first.
fn least_recently_shown(shown: &[Option<u64>]) -> Option<usize> {
    shown
        .iter()
        .enumerate()
        .filter_map(|(index, at)| at.map(|at| (at, index)))
        .min()
        .map(|(_, index)| index)
}

/// The earlier of two times, either of which may be none.
fn earliest(a: Option<Duration>, b: Option<Duration>) -> Option<Duration> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// What the user is told when the clipboard cannot be reached.
fn clipboard_notice(error: &str) -> String {
    format!("The clipboard could not be reached: {error}")
}

/// What a frame drawn into the window's buffer changed of it
/// ([`Session::draw_window`]): all of it, or the rectangles `[x, y,
/// width, height]` to present, none when nothing changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Damage {
    All,
    Rects(Vec<[u32; 4]>),
}

/// Copies RGBA8 pixels into 0RGB ones, as the surface takes them.
fn put(rgba: &[u8], out: &mut [u32]) {
    let (pixels, _) = rgba.as_chunks::<4>();
    for (dst, [r, g, b, _]) in out.iter_mut().zip(pixels) {
        *dst = (*r as u32) << 16 | (*g as u32) << 8 | *b as u32;
    }
}

/// Prints what the shown page's scripts wrote to its console, and the
/// errors they reported, to the standard error (M24.7): the console a
/// developer would read until the browser has its own (M36).
pub(crate) fn print_console(engine: &mut impl View) {
    for entry in engine.take_console() {
        if let Some(line) = console_line(&entry) {
            eprintln!("{line}");
        }
    }
}

/// Prints what the DevTools panel's own scripts wrote to their console
/// (M36), which is the browser's, to the standard error.
fn print_panel_console(panel: &mut impl View) {
    for entry in panel.take_console() {
        if let Some(line) = console_line(&entry) {
            eprintln!("devtools {line}");
        }
    }
}

/// A console entry as printed: its level's name, then its text; nothing
/// for a group's end or a clearing, which have none (M36).
fn console_line(entry: &engine::ConsoleEntry) -> Option<String> {
    if matches!(
        entry.kind,
        engine::ConsoleKind::GroupEnd | engine::ConsoleKind::Clear
    ) {
        return None;
    }
    let level = match entry.level {
        engine::ConsoleLevel::Log => "log",
        engine::ConsoleLevel::Info => "info",
        engine::ConsoleLevel::Warn => "warn",
        engine::ConsoleLevel::Error => "error",
        engine::ConsoleLevel::Debug => "debug",
    };
    Some(format!("console: {level} {}", entry.text))
}

#[cfg(test)]
mod tests;
