//! The window's one panel: what a page opens beside the page shown (a file,
//! an issue, the brain, Send, a search) stands in it as a tab, at the
//! window's edge. The shell owns it: it makes room for it, so the page
//! beside squeezes and nothing is covered; it draws its tabs, the head of
//! the content that shows and its edge, dragged to size it and kept. Close,
//! Escape with the keyboard in it and the shown content's own key hide it
//! with its tabs kept; a click outside it takes the keyboard away and leaves
//! it open, unless its content is about one thing on the page and closes
//! itself then ([`PanelView::clicked_outside`]). A tab closes with its ×, a
//! middle click, its menu, or Ctrl+W, and the one shown before it shows.

use crate::chords::Run;
use crate::hub::SideOn;
use crate::tabs::Tabs;
use crate::theme::{Theme, motion};
use crate::widgets::kit::{self, GripEdge, Phase};
use crate::widgets::pane;
use gpui::{
    AnyElement, AnyView, App, Context, Entity, FocusHandle, KeyDownEvent, Render, SharedString,
    Window, div, ease_out_quint, prelude::*, px,
};
use std::rc::Rc;
use std::time::{Duration, Instant};

type Head = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;
type MayClose = Rc<dyn Fn(&mut Window, &mut App) -> bool>;
type Focus = Rc<dyn Fn(&App) -> Option<FocusHandle>>;

/// What a page shows in the panel.
pub trait PanelView: Render {
    /// What its tab says: a page's name, an issue's title, a file's name.
    fn label(&self, cx: &App) -> SharedString;

    /// The line under the tabs: what the content is of, and acts on what
    /// it shows.
    fn head(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement;

    /// Whether Back takes the content itself a step back now (from a file
    /// to the list it was opened from).
    fn can_go_back(&self, _: &App) -> bool {
        false
    }

    /// Back, when [`PanelView::can_go_back`].
    fn go_back(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    /// Its tab is to be closed: false keeps it, as unsaved edits do while
    /// the content asks about them. Hiding the panel closes nothing, but
    /// for content [`Panel::passing`].
    fn may_close(&mut self, _: &mut Window, _: &mut Context<Self>) -> bool {
        true
    }

    /// The page beside was clicked (pressed and let go in place with the
    /// left button, nothing open over it), heard before the page acts on
    /// the click. Content the user works beside, as most is, stays: it does
    /// nothing here. Content about one thing on that page closes itself, so
    /// the click may open the next thing in its place.
    fn clicked_outside(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    /// Where the keyboard goes when this content comes back into view
    /// with the keyboard in the panel (what opened over it closed).
    fn focus(&self, _: &App) -> Option<FocusHandle> {
        None
    }
}

/// A page's content for the panel, as the shell holds it.
#[derive(Clone)]
pub struct Panel {
    /// `<page>/<name>`: one of a page's contents (Issues has the list and
    /// an item's card).
    pub name: String,
    /// The page that opened it.
    pub page: &'static str,
    pub view: AnyView,
    /// Where it shows: on every page; on every page but its own, which
    /// shows the same (Files); or only on its own, being about what that
    /// page has open (a relay's card).
    pub on: SideOn,
    /// It stands in columns side by side, so the panel opens at the wide
    /// width ([`crate::theme::size::PANEL_WIDE`]) while it shows.
    pub wide: bool,
    /// It is there for one act and closes when that is done (Send, a
    /// relay's card): hiding the panel closes it.
    pub passing: bool,
    pub(crate) label: Rc<dyn Fn(&App) -> SharedString>,
    pub(crate) head: Head,
    pub(crate) can_go_back: Rc<dyn Fn(&App) -> bool>,
    pub(crate) go_back: Run,
    pub(crate) may_close: MayClose,
    pub(crate) clicked_outside: Run,
    pub(crate) focus: Focus,
}

impl Panel {
    /// `view` as content named `name` (unique within its page). Its page
    /// is set by [`crate::Host::show_panel`].
    pub fn new<T: PanelView>(name: &str, view: Entity<T>) -> Self {
        let (label, head, back, go, close, outside, focus) = (
            view.downgrade(),
            view.downgrade(),
            view.downgrade(),
            view.downgrade(),
            view.downgrade(),
            view.downgrade(),
            view.downgrade(),
        );
        Self {
            name: name.to_string(),
            page: "",
            view: view.into(),
            on: SideOn::EveryPage,
            wide: false,
            passing: false,
            label: Rc::new(move |cx| {
                label
                    .upgrade()
                    .map(|v| v.read(cx).label(cx))
                    .unwrap_or_default()
            }),
            head: Rc::new(move |window, cx| {
                head.update(cx, |v, cx| v.head(window, cx))
                    .unwrap_or_else(|_| gpui::IntoElement::into_any_element(gpui::Empty))
            }),
            can_go_back: Rc::new(move |cx| {
                back.upgrade().is_some_and(|v| v.read(cx).can_go_back(cx))
            }),
            go_back: Rc::new(move |window, cx| {
                let _ = go.update(cx, |v, cx| v.go_back(window, cx));
            }),
            may_close: Rc::new(move |window, cx| {
                close
                    .update(cx, |v, cx| v.may_close(window, cx))
                    .unwrap_or(true)
            }),
            clicked_outside: Rc::new(move |window, cx| {
                let _ = outside.update(cx, |v, cx| v.clicked_outside(window, cx));
            }),
            focus: Rc::new(move |cx| focus.upgrade().and_then(|v| v.read(cx).focus(cx))),
        }
    }

    /// Standing in columns side by side while `wide`: the panel opens at
    /// its wide width.
    pub fn wide(mut self, wide: bool) -> Self {
        self.wide = wide;
        self
    }

    /// There for one act: it closes when that is done or the panel hides.
    pub fn passing(mut self) -> Self {
        self.passing = true;
        self
    }

    pub fn label(&self, cx: &App) -> SharedString {
        (self.label)(cx)
    }

    /// Shown on every page but its own page.
    pub fn off_its_page(mut self) -> Self {
        self.on = SideOn::OtherPages;
        self
    }

    /// The header between Back and Close.
    pub fn head(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        (self.head)(window, cx)
    }

    pub fn can_go_back(&self, cx: &App) -> bool {
        (self.can_go_back)(cx)
    }

    pub fn go_back(&self, window: &mut Window, cx: &mut App) {
        (self.go_back)(window, cx)
    }

    pub fn may_close(&self, window: &mut Window, cx: &mut App) -> bool {
        (self.may_close)(window, cx)
    }

    pub fn clicked_outside(&self, window: &mut Window, cx: &mut App) {
        (self.clicked_outside)(window, cx)
    }

    pub fn focus(&self, cx: &App) -> Option<FocusHandle> {
        (self.focus)(cx)
    }

    /// Shown only on its own page.
    pub fn on_its_page(mut self) -> Self {
        self.on = SideOn::OwnPage;
        self
    }

    /// Whether it stands while page `shown` shows.
    pub fn shows_on(&self, shown: &str) -> bool {
        self.on.stands(self.page, shown)
    }
}

/// How a column at the window's edge slides as it opens and goes: it
/// remembers whether it was drawn open and when that last changed.
#[derive(Default)]
pub struct Slide {
    drawn: Option<bool>,
    moved: Option<Instant>,
}

impl Slide {
    /// The share of its width the column shows this frame, while `open`:
    /// all of it once it has slid in, none once it has slid out (`None`:
    /// nothing to draw). A change of `open` since the last frame starts a
    /// slide, which follows the clock on the wall a frame at a time.
    pub fn share(&mut self, open: bool, window: &mut Window) -> Option<f32> {
        let slide = Duration::from_millis(motion::PANEL_SLIDE);
        if self.drawn != Some(open) {
            if self.drawn.is_some() {
                self.moved = Some(Instant::now());
            }
            self.drawn = Some(open);
        }
        let Some(at) = self.moved.filter(|at| at.elapsed() < slide) else {
            return open.then_some(1.);
        };
        // Drawn again each frame until the slide ends, so a column put
        // away is gone once it has slid out.
        window.request_animation_frame();
        let x = ease_out_quint()(at.elapsed().as_secs_f32() / slide.as_secs_f32());
        Some(if open { x } else { 1. - x })
    }
}

/// What a press on one of its controls does.
pub type Act = Rc<dyn Fn(&mut Window, &mut App)>;
type Sized = Rc<dyn Fn(f32, bool, &mut Window, &mut App)>;

/// The row of tabs over a column's head, and what Ctrl+W does.
pub struct Tabbed {
    pub row: AnyElement,
    pub close_shown: Act,
}

/// A column at the window's edge, as the kit draws it everywhere: Swarm's
/// panel, and a standalone app's own column (Desk's list of asks). One
/// header (Back where it applies, the content's head, its close control), the content
/// under it, sized by the grip on its inner edge ([`kit::grip`]), sliding
/// in and out ([`Slide`]). Escape with the keyboard in it closes it, or
/// does what [`EdgeColumn::escape`] says. It
/// takes the place it is put in a row; the page beside gives way.
pub struct EdgeColumn {
    /// Names its elements: `panel` is Swarm's.
    pub id: &'static str,
    /// At the window's left edge, its grip on its right.
    pub left: bool,
    pub width: f32,
    /// The least and most it is dragged to.
    pub range: (f32, f32),
    /// The width a double click on its grip puts back.
    pub first_width: f32,
    /// Its tabs, over the head: Close then stands at their row's end.
    pub tabs: Option<Tabbed>,
    pub head: AnyElement,
    pub content: AnyElement,
    /// What has the keyboard while it is within.
    pub focus: FocusHandle,
    /// Back, when it applies.
    pub back: Option<Act>,
    pub close: Act,
    /// What Escape does where it is not Close: Swarm's panel closes content
    /// there for one act alone.
    pub escape: Option<Act>,
    /// The keys that close it, in Close's tip.
    pub close_keys: &'static str,
    /// The width dragged, and whether to keep it (the grip let go).
    pub sized: Sized,
}

impl EdgeColumn {
    /// The column, `share` of it shown as it slides ([`Slide::share`]).
    pub fn render(self, t: &Theme, share: f32, window: &mut Window, cx: &mut App) -> AnyElement {
        let Self {
            id,
            left,
            width,
            range,
            first_width,
            tabs,
            head,
            content,
            focus,
            back,
            close,
            escape,
            close_keys,
            sized,
        } = self;
        let on_escape = escape.unwrap_or_else(|| close.clone());
        let shut = kit::close(t, format!("{id}-close"), Some(close_keys))
            .on_click(move |_, window, cx| close(window, cx));
        let (tabs, close_shown) = match tabs {
            Some(tabs) => (Some(tabs.row), Some(tabs.close_shown)),
            None => (None, None),
        };
        let (over, beside) = match tabs {
            Some(row) => {
                let row = kit::tab_bar(t)
                    .flex_none()
                    .h(px(crate::theme::size::TAB_BAR))
                    .child(row)
                    .child(div().flex_none().flex().items_center().child(shut));
                (Some(row), None)
            }
            None => (None, Some(shut)),
        };
        let column = div()
            .id(format!("{id}-content"))
            .track_focus(&focus)
            .key_context("Panel")
            .size_full()
            .flex()
            .flex_col()
            .bg(t.surface)
            .when(left, |d| d.border_r_1())
            .when(!left, |d| d.border_l_1())
            .border_color(t.divider)
            .on_key_down(move |e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    on_escape(window, cx);
                }
                // A text field with the keyboard has taken it to delete a
                // word.
                if let Some(close_shown) = &close_shown
                    && e.keystroke.key == "w"
                    && e.keystroke.modifiers == gpui::Modifiers::control()
                {
                    cx.stop_propagation();
                    close_shown(window, cx);
                }
            })
            .children(over)
            .child(
                pane::head(t)
                    .when_some(back, |d, back| {
                        let selector = format!("{id}-back");
                        d.child(
                            pane::act(t, format!("{id}-back"), "Back")
                                .debug_selector(move || selector)
                                .on_click(move |_, window, cx| back(window, cx)),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .items_center()
                            .gap(px(crate::theme::size::HEAD_GAP))
                            .child(head),
                    )
                    .children(beside),
            )
            .child(div().flex_1().min_h_0().flex().flex_col().child(content));
        // The grip lies outside the frame, which clips its column as it
        // slides, and is drawn over the page beside.
        let grip = kit::grip(
            t,
            format!("{id}-grip"),
            if left {
                GripEdge::Right
            } else {
                GripEdge::Left
            },
            width,
            range,
            window,
            cx,
            move |width, phase, window, cx| {
                let (width, keep) = match phase {
                    Phase::Moving => (width, false),
                    Phase::Kept => (width, true),
                    Phase::Reset => (first_width, true),
                };
                sized(width, keep, window, cx);
            },
        );
        let frame = div()
            .id((gpui::SharedString::from(id), left as usize))
            .debug_selector(move || format!("{id}-{}", if left { "left" } else { "right" }))
            .flex_none()
            .h_full()
            .relative()
            .overflow_hidden()
            .w(px(width * share))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .w(px(width))
                    .when(left, |d| d.right_0())
                    .when(!left, |d| d.left_0())
                    .child(column),
            );
        div()
            .flex_none()
            .h_full()
            .relative()
            .child(frame)
            .child(grip)
            .into_any_element()
    }
}

/// What the panel holds: content with a name and a page.
pub trait Named {
    fn name(&self) -> &str;
    fn page(&self) -> &str;
    /// Whether it stands while page `shown` shows.
    fn stands_on(&self, _shown: &str) -> bool {
        true
    }
}

impl Named for Panel {
    fn name(&self) -> &str {
        &self.name
    }
    fn page(&self) -> &str {
        self.page
    }
    fn stands_on(&self, shown: &str) -> bool {
        self.shows_on(shown)
    }
}

/// One part of the panel: what is open in it as tabs, one of them showing.
#[derive(Clone)]
pub struct Part<T = Panel> {
    contents: Vec<T>,
    tabs: Tabs<String>,
}

impl<T: Named> Part<T> {
    fn with(content: T) -> Self {
        let mut part = Self {
            contents: Vec::new(),
            tabs: Tabs::default(),
        };
        part.show(content);
        part
    }

    fn content(&self, name: &str) -> Option<&T> {
        self.contents.iter().find(|c| c.name() == name)
    }

    /// The content whose tab shows while page `page` does: the last one
    /// shown of those that stand on it.
    pub fn shown_on(&self, page: &str) -> Option<&T> {
        let recent = self.tabs.recent().iter();
        recent
            .filter_map(|name| self.content(name))
            .find(|c| c.stands_on(page))
    }

    /// What is open and stands on page `page`, in the order of its tabs.
    pub fn tabs_on(&self, page: &str) -> impl Iterator<Item = &T> {
        let tabs = self.tabs.open.iter();
        tabs.filter_map(|t| self.content(&t.key))
            .filter(move |c| c.stands_on(page))
    }

    /// Shows `content` in its own tab, or in a new one after the one shown.
    fn show(&mut self, content: T) {
        let name = content.name().to_owned();
        let after = self.tabs.recent().first().and_then(|k| self.tabs.at(k));
        self.contents.retain(|c| c.name() != name);
        self.contents.push(content);
        self.tabs.show(name, true, after);
    }

    fn close(&mut self, name: &str) {
        self.contents.retain(|c| c.name() != name);
        self.tabs.close(&name.to_owned());
    }
}

/// What the panel holds and whether it shows. Its parts stand one above
/// another, each with tabs of its own; it has one part until it can split.
/// Hidden, it keeps everything open in it.
#[derive(Clone)]
pub struct Parts<T = Panel> {
    parts: Vec<Part<T>>,
    pub open: bool,
    /// What opened a hidden panel for itself alone. The panel is still
    /// hidden but for these: on a page where none of them stands, and once
    /// all have closed. Empty when the user has the panel open.
    alone: Vec<String>,
}

impl<T> Default for Parts<T> {
    fn default() -> Self {
        Self {
            parts: Vec::new(),
            open: false,
            alone: Vec::new(),
        }
    }
}

impl<T: Named> Parts<T> {
    pub fn parts(&self) -> &[Part<T>] {
        &self.parts
    }

    /// The content showing in each part while page `page` shows, also in a
    /// hidden panel, which may still be sliding out.
    /// A hidden panel opened for some content alone shows nothing beside a
    /// page where none of it stands.
    pub fn shown_on(&self, page: &str) -> impl Iterator<Item = &T> {
        let mut alone = self.alone.iter().filter_map(|name| self.get(name));
        let is_hidden_here = !self.alone.is_empty() && !alone.any(|c| c.stands_on(page));
        let parts = self.parts.iter().filter(move |_| !is_hidden_here);
        parts.filter_map(move |p| p.shown_on(page))
    }

    /// Content `name`, showing or not.
    pub fn get(&self, name: &str) -> Option<&T> {
        self.parts.iter().find_map(|p| p.content(name))
    }

    /// Content `name`, to change in place.
    pub fn get_mut(&mut self, name: &str) -> Option<&mut T> {
        self.parts
            .iter_mut()
            .flat_map(|p| p.contents.iter_mut())
            .find(|c| c.name() == name)
    }

    /// Shows `content` in a tab, its own where it has one, and the panel
    /// with it. One that comes `alone` (Send, what a page shows of its own)
    /// leaves a hidden panel hidden but for itself; any other opens it.
    pub fn show(&mut self, content: T, alone: bool) {
        let name = content.name().to_owned();
        let was_hidden = !self.open || !self.alone.is_empty();
        if !alone {
            self.alone.clear();
        } else if was_hidden && !self.alone.contains(&name) {
            self.alone.push(name.clone());
        }
        let at = self
            .parts
            .iter()
            .position(|p| p.content(&name).is_some())
            .unwrap_or(0);
        match self.parts.get_mut(at) {
            Some(part) => part.show(content),
            None => self.parts.push(Part::with(content)),
        }
        self.open = true;
    }

    /// Shows the tab of `name`, if it is open.
    pub fn select(&mut self, name: &str) {
        for part in &mut self.parts {
            if part.content(name).is_some() {
                part.tabs.show(name.to_owned(), true, None);
                if !self.alone.iter().any(|n| n == name) {
                    self.alone.clear();
                }
            }
        }
    }

    /// Shows or hides the panel; an empty one stays hidden.
    pub fn set_open(&mut self, open: bool) {
        self.open = open && !self.parts.is_empty();
        self.alone.clear();
    }

    /// Closes the tab of `name`: the one shown before it shows. The panel
    /// hides when none is left, or when the last it was opened for alone
    /// closes.
    pub fn remove(&mut self, name: &str) {
        for part in &mut self.parts {
            part.close(name);
        }
        self.parts.retain(|p| !p.contents.is_empty());
        let was_alone = self.alone.iter().any(|n| n == name);
        self.alone.retain(|n| n != name);
        if self.parts.is_empty() || (was_alone && self.alone.is_empty()) {
            self.set_open(false);
        }
    }

    /// Content `name` shows beside page `page`, the panel open.
    pub fn shows(&self, name: &str, page: &str) -> bool {
        self.open && self.shown_on(page).any(|c| c.name() == name)
    }

    /// Whether content of page `lender` shows beside page `page`, the panel
    /// open.
    pub fn lends(&self, lender: &str, page: &str) -> bool {
        self.open && self.shown_on(page).any(|c| c.page() == lender)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Content(&'static str, &'static str);
    impl Named for Content {
        fn name(&self) -> &str {
            self.0
        }
        fn page(&self) -> &str {
            self.1
        }
    }
    const FILES: Content = Content("files/files", "files");
    const ISSUES: Content = Content("issue/list", "issue");
    const SEND: Content = Content("sessions/send", "sessions");

    fn tabs(parts: &Parts<Content>) -> Vec<&str> {
        parts
            .parts
            .iter()
            .flat_map(|p| p.tabs_on(""))
            .map(|c| c.0)
            .collect()
    }

    #[test]
    fn what_is_opened_stays_in_tabs_and_closing_one_shows_the_one_before() {
        let mut parts = Parts::default();
        parts.set_open(true);
        assert!(!parts.open, "nothing to show");
        parts.show(FILES, false);
        parts.show(ISSUES, false);
        assert!(parts.shows("issue/list", "") && !parts.shows("files/files", ""));
        assert!(parts.lends("issue", "") && !parts.lends("files", ""));
        // Shown again, a content comes forward where its tab stands.
        parts.show(FILES, false);
        assert_eq!(tabs(&parts), ["files/files", "issue/list"]);
        parts.select("issue/list");
        parts.remove("issue/list");
        assert!(parts.shows("files/files", ""));
        // Hidden, it keeps its tabs, and shows as it was left.
        parts.show(ISSUES, false);
        parts.set_open(false);
        assert!(!parts.shows("issue/list", "") && !parts.lends("issue", ""));
        parts.set_open(true);
        assert!(parts.shows("issue/list", ""));
        assert_eq!(tabs(&parts), ["files/files", "issue/list"]);
        parts.remove("issue/list");
        parts.remove("files/files");
        assert!(!parts.open && parts.shown_on("").next().is_none());
    }

    #[test]
    fn a_hidden_panel_shows_only_what_opened_it_and_only_where_that_stands() {
        struct On(&'static str, Option<&'static str>);
        impl Named for On {
            fn name(&self) -> &str {
                self.0
            }
            fn page(&self) -> &str {
                self.1.unwrap_or_default()
            }
            fn stands_on(&self, shown: &str) -> bool {
                self.1.is_none_or(|page| page == shown)
            }
        }
        let shown = |parts: &Parts<On>, page: &str| {
            let first = parts.shown_on(page).next().map(|c| c.0);
            first.filter(|_| parts.open)
        };
        let mut parts = Parts::default();
        parts.show(On("issues", None), false);
        parts.set_open(false);
        // A card and a text of Relays' own, then Send beside the terminals.
        parts.show(On("card", Some("relays")), true);
        parts.show(On("text", Some("relays")), true);
        assert_eq!(shown(&parts, "terminals"), None);
        parts.show(On("send", None), true);
        assert_eq!(shown(&parts, "terminals"), Some("send"));
        parts.remove("send");
        assert_eq!(shown(&parts, "terminals"), None);
        parts.remove("text");
        assert_eq!(shown(&parts, "relays"), Some("card"));
        // The user takes up what was hidden: it is open everywhere.
        parts.select("issues");
        assert_eq!(shown(&parts, "terminals"), Some("issues"));
        parts.remove("card");
        assert_eq!(shown(&parts, "terminals"), Some("issues"));
    }

    #[test]
    fn a_panel_opened_for_send_alone_hides_with_it_and_keeps_its_tabs() {
        let mut parts = Parts::default();
        parts.show(FILES, false);
        parts.set_open(false);
        parts.show(SEND, true);
        parts.remove("sessions/send");
        assert!(!parts.open);
        assert_eq!(tabs(&parts), ["files/files"]);
        // Something else shown meanwhile: the panel stays.
        parts.show(SEND, true);
        parts.select("files/files");
        parts.remove("sessions/send");
        assert!(parts.shows("files/files", ""));
        // Open before Send, it stays too.
        parts.show(SEND, true);
        parts.remove("sessions/send");
        assert!(parts.shows("files/files", ""));
    }
}
