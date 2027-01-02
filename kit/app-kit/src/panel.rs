//! What stands in the window's one column for panels: what a page opens beside the page shown (a file,
//! an issue, the brain, Send, a search) stands in it as a tab, at the
//! window's edge. The shell owns it: it makes room for it, so the page
//! beside squeezes and nothing is covered; it draws its tabs, the head of
//! the content that shows and its edge, dragged to size it and kept. Its
//! name on the bar, Escape with the keyboard in it and the shown content's
//! own key hide it with its tabs kept; a click outside it takes the keyboard away and leaves
//! it open, unless its content is about one thing on the page and closes
//! itself then ([`PanelView::clicked_outside`]). A tab closes with its ×, a
//! middle click, its menu, or Ctrl+W, and the one shown before it shows.
//! The panel splits into parts one above another ([`Parts`]), each with tabs
//! of its own; what is opened from one part shows in another. The user may
//! have several panels, one shown at a time ([`crate::panels`]).
//! Content there for one act ([`Panel::passing`]: Send, a relay's card) has
//! no tab: it stands under the tabs, or alone while they are hidden, and
//! goes when its act is done, with its × or with Escape.

use crate::chords::Run;
use crate::hub::SideOn;
use crate::tabs::Tabs;
use crate::theme::{Theme, motion};
use crate::widgets::kit::{self, GripEdge, Phase};
use crate::widgets::pane;
use gpui::{
    AnyElement, AnyView, App, Context, Div, Entity, FocusHandle, KeyDownEvent, Render,
    SharedString, Window, div, ease_out_quint, prelude::*, px,
};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

type Head = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;
type MayClose = Rc<dyn Fn(&mut Window, &mut App) -> bool>;
type Focus = Rc<dyn Fn(&App) -> Option<FocusHandle>>;
type KeptNow = Rc<dyn Fn(&App) -> Option<Kept>>;

/// What a page shows in the panel.
pub trait PanelView: Render {
    /// What its tab says: a page's name, an issue's title, a file's name.
    fn label(&self, cx: &App) -> SharedString;

    /// The line under the tabs: what the content is of, and acts on what
    /// it shows.
    fn head(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement;

    /// Whether Back takes what the tab shows a step back now (from a brain
    /// page to its list, from an issue to the one that named it).
    fn can_go_back(&self, _: &App) -> bool {
        false
    }

    /// Back, when [`PanelView::can_go_back`].
    fn go_back(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    /// By what its page opens it again after a restart; `None` for what does
    /// not come back, such as a search's output.
    fn kept(&self, _: &App) -> Option<Kept> {
        None
    }

    /// Its tab is to be closed: false keeps it, as unsaved edits do while
    /// the content asks about them. Hiding the panel closes nothing, but
    /// for content [`Panel::passing`].
    fn may_close(&mut self, _: &mut Window, _: &mut Context<Self>) -> bool {
        true
    }

    /// The user closed its last tab: what it kept running ends. It may still
    /// be open after [`PanelView::may_close`] said yes.
    fn closed(&mut self, _: &mut Context<Self>) {}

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

/// What brings a content back after a restart.
#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    /// The page that opens it, when that is not the one that made it: a tab
    /// waiting to be opened again is no page's own.
    pub(crate) page: Option<String>,
    /// The name it has in the panel when it is opened anew.
    pub name: String,
    /// Where in it the user was, as its page says it: a list's project.
    pub place: Option<String>,
    /// The node it is read from, when it is one node's: it waits for that
    /// one to answer.
    pub node: Option<ahjo_core::NodeId>,
}

impl Kept {
    /// By its `name` in the panel, on whichever node.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            page: None,
            name: name.into(),
            place: None,
            node: None,
        }
    }

    /// Left at `place`.
    pub fn at(mut self, place: Option<String>) -> Self {
        self.place = place;
        self
    }

    /// Read from `node`.
    pub fn on(mut self, node: ahjo_core::NodeId) -> Self {
        self.node = Some(node).filter(|node| !node.0.is_empty());
        self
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
    /// relay's card): it stands under the tabs, and hiding the panel closes
    /// it.
    pub passing: bool,
    /// Merely clicked: the next one clicked takes its tab, until it is kept
    /// ([`crate::Host::keep_panel`]).
    pub preview: bool,
    /// It was brought back and not opened yet.
    pub waiting: Option<Entity<crate::kept_panels::Waiting>>,
    pub(crate) label: Rc<dyn Fn(&App) -> SharedString>,
    pub(crate) kept: KeptNow,
    pub(crate) head: Head,
    pub(crate) can_go_back: Rc<dyn Fn(&App) -> bool>,
    pub(crate) go_back: Run,
    pub(crate) may_close: MayClose,
    pub(crate) closed: Rc<dyn Fn(&mut App)>,
    pub(crate) clicked_outside: Run,
    pub(crate) focus: Focus,
}

impl Panel {
    /// `view` as content named `name` (unique within its page). Its page
    /// is set by [`crate::Host::show_panel`].
    pub fn new<T: PanelView>(name: &str, view: Entity<T>) -> Self {
        let (label, kept, head, back, go, close, closed, outside, focus) = (
            view.downgrade(),
            view.downgrade(),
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
            preview: false,
            waiting: None,
            kept: Rc::new(move |cx| kept.upgrade().and_then(|v| v.read(cx).kept(cx))),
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
            closed: Rc::new(move |cx| {
                let _ = closed.update(cx, |v, cx| v.closed(cx));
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
    /// Under the tabs the user drags its top edge, its height kept by its name.
    pub fn passing(mut self) -> Self {
        self.passing = true;
        self
    }

    /// Merely clicked: its tab is in italics, and the next one clicked in
    /// that part takes its place, unless it is kept first.
    pub fn preview(mut self, preview: bool) -> Self {
        self.preview = preview;
        self
    }

    pub fn label(&self, cx: &App) -> SharedString {
        (self.label)(cx)
    }

    pub(crate) fn kept(&self, cx: &App) -> Option<Kept> {
        (self.kept)(cx)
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

    pub fn closed(&self, cx: &mut App) {
        (self.closed)(cx)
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

/// A column at the window's edge, as the kit draws it everywhere: Swarm's
/// panel, and a standalone app's own column (Desk's list of asks). One
/// [`Section`] or more one above another, sized by the grip on its inner edge ([`kit::grip`]), sliding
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
    /// What stands in it from the top ([`Section::render`]), and how high
    /// each is; one without a height takes the room the others leave.
    pub body: Vec<(AnyElement, Option<f32>)>,
    /// What has the keyboard while it is within.
    pub focus: FocusHandle,
    pub close: Act,
    /// What Ctrl+W does, where it closes what shows.
    pub close_shown: Option<Act>,
    /// What Escape does where it is not Close: Swarm's panel closes content
    /// there for one act alone.
    pub escape: Option<Act>,
    /// The width dragged, and whether to keep it (the grip let go).
    pub sized: Sized,
}

/// One content of a column as the kit draws it everywhere: a header (Back
/// where it applies, the content's head, Close) and the content under it,
/// with its tabs over both where it has some.
pub struct Section {
    /// Names its elements: `<id>-back`, `<id>-close`.
    pub id: &'static str,
    /// Its tabs, over the head.
    pub tabs: Option<AnyElement>,
    pub head: AnyElement,
    pub content: AnyElement,
    /// Back, when it applies.
    pub back: Option<Act>,
    /// Close, with the keys its tip names.
    pub close: Option<(Act, &'static str)>,
}

impl Section {
    pub fn render(self, t: &Theme) -> Div {
        let id = self.id;
        let shut = self.close.map(|(close, keys)| {
            kit::close(t, format!("{id}-close"), Some(keys))
                .on_click(move |_, window, cx| close(window, cx))
        });
        let over = self.tabs.map(|row| {
            kit::tab_bar(t)
                .flex_none()
                .h(px(crate::theme::size::TAB_BAR))
                .child(row)
        });
        let head = pane::head(t)
            .when_some(self.back, |d, back| {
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
                    .child(self.head),
            )
            .children(shut);
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(over)
            .child(head)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(self.content),
            )
    }
}

/// The heights of parts that share `room` by `shares`, none under `least`
/// where there is room for that.
pub fn heights(shares: &[f32], room: f32, least: f32) -> Vec<f32> {
    let least = least.min(room / shares.len().max(1) as f32);
    let mut low = vec![false; shares.len()];
    loop {
        let sum = |of: bool| -> f32 {
            let pairs = shares.iter().zip(&low);
            pairs.filter(|(_, l)| **l == of).map(|(s, _)| s).sum()
        };
        let left = room - least * low.iter().filter(|l| **l).count() as f32;
        let each = left / sum(false).max(f32::EPSILON);
        let more: Vec<usize> = (0..shares.len())
            .filter(|i| !low[*i] && shares[*i] * each < least - 0.01)
            .collect();
        if more.is_empty() {
            let at = |i: usize| if low[i] { least } else { shares[i] * each };
            return (0..shares.len()).map(at).collect();
        }
        for i in more {
            low[i] = true;
        }
    }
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
            body,
            focus,
            close,
            close_shown,
            escape,
            sized,
        } = self;
        let on_escape = escape.unwrap_or(close);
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
            .children(body.into_iter().enumerate().map(|(i, (section, height))| {
                div()
                    .map(|d| match height {
                        Some(height) => d.flex_none().h(px(height)),
                        None => d.flex_1().min_h_0(),
                    })
                    .when(i > 0, |d| d.border_t_1().border_color(t.divider))
                    .child(section)
            }));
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
    /// Whether it is there for one act, under the tabs.
    fn is_passing(&self) -> bool {
        false
    }
    /// Whether it was merely clicked, so the next one takes its tab.
    fn is_preview(&self) -> bool {
        false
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
    fn is_passing(&self) -> bool {
        self.passing
    }
    fn is_preview(&self) -> bool {
        self.preview
    }
}

/// One part of the panel: what is open in it as tabs, one of them showing.
#[derive(Clone)]
pub struct Part<T = Panel> {
    id: PartId,
    contents: Vec<T>,
    tabs: Tabs<String>,
    /// Its height beside the others', as a share: those of the parts drawn
    /// are weighed against each other.
    share: f32,
}

/// Names a part for as long as it stands.
pub type PartId = usize;

/// Which side of a part a tab is put on, in a part of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Beside {
    Above,
    Below,
}

impl<T: Named> Part<T> {
    fn with(content: T, keep: bool, id: PartId, share: f32) -> Self {
        let mut part = Self {
            id,
            share,
            contents: Vec::new(),
            tabs: Tabs::default(),
        };
        part.put(content, keep);
        part
    }

    pub fn id(&self) -> PartId {
        self.id
    }

    pub fn share(&self) -> f32 {
        self.share
    }

    /// Its tabs in their order, each with whether it was merely clicked.
    pub fn tabs(&self) -> impl Iterator<Item = (&T, bool)> {
        let tabs = self.tabs.open.iter();
        tabs.filter_map(|t| Some((self.content(&t.key)?, t.preview)))
    }

    /// Its tabs by name as last shown, the one shown now first.
    pub fn recent(&self) -> &[String] {
        self.tabs.recent()
    }

    /// Everything open in it, on whichever page.
    pub fn contents(&self) -> &[T] {
        &self.contents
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

    /// Whether content `name` is in the tab the next one clicked takes.
    pub fn is_preview(&self, name: &str) -> bool {
        self.tabs.is_preview(&name.to_owned())
    }

    /// Shows `content` in its own tab, or in a new one after the one shown;
    /// one not to `keep`, merely clicked, in the tab of the one before it.
    fn put(&mut self, content: T, keep: bool) {
        let name = content.name().to_owned();
        let after = self.tabs.recent().first().and_then(|k| self.tabs.at(k));
        self.contents.retain(|c| c.name() != name);
        self.tabs.show(name, keep, after);
        self.contents.push(content);
        self.contents
            .retain(|c| self.tabs.open.iter().any(|t| t.key == c.name()));
    }

    fn close(&mut self, name: &str) {
        self.contents.retain(|c| c.name() != name);
        self.tabs.close(&name.to_owned());
    }
}

/// What the panel holds and whether it shows. Its parts stand one above
/// another, each with tabs of its own; a tab put above or below a part makes
/// one more, and a part goes when its last tab does.
/// Hidden, it keeps every tab. Content there for one act stands under them,
/// whether they show or are hidden.
#[derive(Clone)]
pub struct Parts<T = Panel> {
    parts: Vec<Part<T>>,
    /// The next part's name, given once among all the user's panels.
    next: Rc<Cell<PartId>>,
    /// The parts in the order last used, the last first.
    used: Vec<PartId>,
    /// The part the user acts in now (pressed or typed in last), if any:
    /// what is opened from it shows in another, so it stays in view.
    acting: Option<PartId>,
    /// The parts there was no height for when the panel was last drawn.
    gave_way: Vec<PartId>,
    /// The tabs show; what is there for one act shows without them too.
    open: bool,
    /// The tabs that opened a hidden panel for themselves alone. The tabs
    /// are still hidden but for these: on a page where none of them stands,
    /// and once all have closed. Empty when the user has the panel open.
    alone: Vec<String>,
    /// What is there for one act, the last opened on top: Send opened over
    /// a relay's card gives the card back.
    passing: Vec<T>,
    /// A tab was asked for after what is there for one act: where there is
    /// no room for both, the last asked for shows.
    tabs_last: bool,
    /// What a command opened while the panel was hidden, by name, until the
    /// user opens the panel ([`Self::offer`]).
    news: Vec<String>,
    /// Of that, what is there for one act: it shows once the panel does.
    held: Vec<T>,
}

impl<T> Default for Parts<T> {
    fn default() -> Self {
        Self {
            parts: Vec::new(),
            next: Rc::default(),
            used: Vec::new(),
            acting: None,
            gave_way: Vec::new(),
            open: false,
            alone: Vec::new(),
            passing: Vec::new(),
            tabs_last: false,
            news: Vec::new(),
            held: Vec::new(),
        }
    }
}

impl<T: Named> Parts<T> {
    /// An empty panel whose parts have names of their own beside this one's.
    pub fn beside(&self) -> Self {
        Self {
            next: self.next.clone(),
            ..Self::default()
        }
    }

    /// Whether its tabs show on every page: not hidden, nor open for one
    /// page's own alone.
    pub fn is_open(&self) -> bool {
        self.open && self.alone.is_empty()
    }

    /// Adds a part under the others as it was kept: its share, its `tabs`
    /// with whether each is kept, and the place of the one shown.
    pub(crate) fn put_back(&mut self, share: f32, shown: usize, tabs: Vec<(T, bool)>) {
        let front = tabs.get(shown).or(tabs.first());
        let Some(front) = front.map(|(content, _)| content.name().to_owned()) else {
            return;
        };
        let mut tabs = tabs.into_iter();
        let id = self.new_id();
        let (content, keep) = tabs.next().expect("it has one");
        let mut part = Part::with(content, keep, id, share.max(0.));
        for (content, keep) in tabs {
            part.put(content, keep);
        }
        part.tabs.show(front, false, None);
        self.parts.push(part);
        self.used.push(id);
    }

    /// The part at `at` is the one last used, if there is one there.
    pub(crate) fn use_at(&mut self, at: usize) {
        if let Some(id) = self.parts.get(at).map(|p| p.id) {
            self.uses(id);
        }
    }

    /// The parts in the order last used, the last first.
    pub fn used(&self) -> &[PartId] {
        &self.used
    }

    /// Makes the parts' shares one whole, whatever they were kept as.
    pub(crate) fn even_out(&mut self) {
        let whole: f32 = self.parts.iter().map(|p| p.share).sum();
        let each = 1. / self.parts.len().max(1) as f32;
        for part in &mut self.parts {
            let share = part.share / whole;
            part.share = if share.is_finite() { share } else { each };
        }
    }

    fn new_id(&self) -> PartId {
        self.next.replace(self.next.get() + 1)
    }

    pub fn parts(&self) -> &[Part<T>] {
        &self.parts
    }

    fn at(&self, id: PartId) -> Option<usize> {
        self.parts.iter().position(|p| p.id == id)
    }

    pub fn part(&self, id: PartId) -> Option<&Part<T>> {
        self.at(id).map(|at| &self.parts[at])
    }

    /// The part holding content `name`'s tab.
    pub fn holding(&self, name: &str) -> Option<PartId> {
        self.part_of(name).map(|at| self.parts[at].id)
    }

    /// Of the parts `ids`, those there is height for in `room`, in their
    /// order. Without room for all, the one last used stands alone; over
    /// what is there for one act (`over`), as many stay as fit: the one it
    /// was opened from, last used, and those used before it.
    pub fn fitting(&self, ids: &[PartId], room: f32, least: f32, over: bool) -> Vec<PartId> {
        let fits = |n: usize| n as f32 * least <= room;
        if fits(ids.len()) {
            return ids.to_vec();
        }
        let mut used: Vec<PartId> = (self.used.iter().copied())
            .filter(|id| ids.contains(id))
            .collect();
        let most = if over { used.len() } else { 1 };
        used.truncate((1..=most).rev().find(|n| fits(*n)).unwrap_or(1));
        let mut ids = ids.to_vec();
        ids.retain(|id| used.contains(id));
        ids
    }

    /// How many parts stand on page `page` once the tab of `name` has one of
    /// its own.
    pub fn count_split(&self, name: &str, page: &str) -> usize {
        let from = self.part_of(name).map(|at| &self.parts[at]);
        let leaves_one = from.is_some_and(|p| p.tabs_on(page).any(|c| c.name() != name));
        self.standing_on(page).count() + usize::from(leaves_one)
    }

    fn part_of(&self, name: &str) -> Option<usize> {
        self.parts.iter().position(|p| p.content(name).is_some())
    }

    /// The parts with a tab standing on page `page`: those drawn there.
    pub fn standing_on(&self, page: &str) -> impl Iterator<Item = &Part<T>> {
        self.parts
            .iter()
            .filter(move |p| p.shown_on(page).is_some())
    }

    /// The panel was drawn without the parts `ids`, for want of height.
    pub fn set_gave_way(&mut self, ids: Vec<PartId>) {
        self.gave_way = ids;
    }

    fn uses(&mut self, id: PartId) {
        self.used.retain(|u| *u != id);
        self.used.insert(0, id);
    }

    /// The user pressed or typed in part `part`, or elsewhere (`None`).
    pub fn act_in(&mut self, part: Option<PartId>) {
        self.acting = part.filter(|id| self.at(*id).is_some());
        if let Some(id) = self.acting {
            self.uses(id);
        }
    }

    /// Where a content without a tab opens beside page `page`: the part last
    /// used of those standing there, but for the one it is opened from and,
    /// while there are others, those out of sight for want of height.
    fn opens_in(&self, page: &str) -> Option<usize> {
        let used = || self.used.iter().filter_map(|id| self.at(*id));
        let stands = |at: &usize| self.parts[*at].shown_on(page).is_some();
        let is_other = |at: &usize| Some(self.parts[*at].id) != self.acting;
        let is_seen = |at: &usize| !self.gave_way.contains(&self.parts[*at].id);
        let seen = used().find(|at| stands(at) && is_other(at) && is_seen(at));
        let other = seen.or_else(|| used().find(|at| stands(at) && is_other(at)));
        other.or_else(|| used().find(stands)).or(used().next())
    }

    /// Brings content `name` forward where it is opened anew: out of sight in
    /// the part it is opened from, its tab goes to another part first.
    pub fn bring(&mut self, name: &str, page: &str) {
        let from = self.part_of(name).filter(|at| {
            let part = &self.parts[*at];
            let is_seen = part.shown_on(page).is_some_and(|c| c.name() == name);
            Some(part.id) == self.acting && !is_seen
        });
        if let Some(from) = from
            && let Some(to) = self.opens_in(page).filter(|to| *to != from)
        {
            let keep = !self.is_preview(name);
            self.put_in(name, self.parts[to].id, keep);
        }
        self.select(name);
    }

    /// Whether the tab of `name` can be put above or below part `part`: it
    /// could not in a part it has to itself on page `page`, which would only
    /// move there.
    pub fn can_split(&self, name: &str, part: PartId, page: &str) -> bool {
        let is_alone = |at: usize| {
            let from = &self.parts[at];
            from.id == part && from.tabs_on(page).all(|c| c.name() == name)
        };
        self.at(part).is_some() && self.part_of(name).is_some_and(|at| !is_alone(at))
    }

    /// Puts the tab of `name` in a part of its own above or below part
    /// `part`, whose height the two share evenly. A tab the user places is
    /// kept, and the panel it is placed in is open, not for it alone.
    pub fn split(&mut self, name: &str, part: PartId, beside: Beside, page: &str) {
        if !self.can_split(name, part, page) {
            return;
        }
        self.alone.clear();
        let Some(content) = self.take(name) else {
            return;
        };
        let Some(at) = self.at(part) else {
            return;
        };
        self.parts[at].share /= 2.;
        let new = Part::with(content, true, self.new_id(), self.parts[at].share);
        self.uses(new.id);
        let at = match beside {
            Beside::Above => at,
            Beside::Below => at + 1,
        };
        self.parts.insert(at, new);
    }

    /// Moves the tab of `name` to part `part`, showing there, and keeps it.
    pub fn move_to(&mut self, name: &str, part: PartId) {
        self.alone.clear();
        self.put_in(name, part, true);
    }

    fn put_in(&mut self, name: &str, part: PartId, keep: bool) {
        let from = self.part_of(name).map(|at| self.parts[at].id);
        if from == Some(part) || self.at(part).is_none() {
            return;
        }
        if let Some(content) = self.take(name)
            && let Some(at) = self.at(part)
        {
            self.parts[at].put(content, keep);
            self.uses(part);
        }
    }

    /// Takes the content `name` out of its part, which goes with its last.
    fn take(&mut self, name: &str) -> Option<T> {
        let at = self.part_of(name)?;
        let part = &mut self.parts[at];
        let i = part.contents.iter().position(|c| c.name() == name)?;
        let content = part.contents.remove(i);
        part.tabs.close(&name.to_owned());
        self.drop_empty();
        Some(content)
    }

    /// Parts without a tab go, and the others take their room.
    fn drop_empty(&mut self) {
        self.parts.retain(|p| !p.contents.is_empty());
        let parts = &self.parts;
        self.used.retain(|id| parts.iter().any(|p| p.id == *id));
        self.acting = self.acting.filter(|id| self.used.contains(id));
    }

    /// Shares anew what the parts of `heights` have together, by the height
    /// each is given.
    pub fn share_out(&mut self, heights: &[(PartId, f32)]) {
        let given: Vec<(usize, f32)> = (heights.iter())
            .filter_map(|(id, height)| Some((self.at(*id)?, *height)))
            .collect();
        let all: f32 = given.iter().map(|(_, height)| height).sum();
        if all <= 0. {
            return;
        }
        let share: f32 = given.iter().map(|(at, _)| self.parts[*at].share).sum();
        for (at, height) in given {
            self.parts[at].share = share * height / all;
        }
    }

    /// Whether content `name` is in a tab the next one clicked takes.
    pub fn is_preview(&self, name: &str) -> bool {
        self.parts.iter().any(|p| p.is_preview(name))
    }

    /// Whether part `part` shows beside page `page` for tabs that opened a
    /// hidden panel for themselves alone.
    fn is_alone_on(&self, part: &Part<T>, page: &str) -> bool {
        let mut alone = self.alone.iter().filter_map(|name| part.content(name));
        alone.any(|c| c.stands_on(page))
    }

    /// Whether the panel's tabs show beside page `page`, or, while none of
    /// them stands there, the list of what can be opened.
    pub fn tabs_stand_open(&self, page: &str) -> bool {
        let is_alone = |part: &Part<T>| self.is_alone_on(part, page);
        self.open && (self.alone.is_empty() || self.parts.iter().any(is_alone))
    }

    /// The parts whose tabs show beside page `page`. Tabs that opened a
    /// hidden panel for themselves alone show only the parts they are in.
    fn open_on(&self, page: &str) -> impl Iterator<Item = &Part<T>> {
        self.standing_on(page).filter(move |part| {
            self.open && (self.alone.is_empty() || self.is_alone_on(part, page))
        })
    }

    /// The content of the tab showing in each part beside page `page`, with
    /// its part.
    pub fn tabs_shown_on(&self, page: &str) -> impl Iterator<Item = (PartId, &T)> {
        self.open_on(page)
            .filter_map(move |p| p.shown_on(page).map(|c| (p.id, c)))
    }

    /// The content of the tab showing in the part last used.
    pub fn last_shown_on(&self, page: &str) -> Option<&T> {
        let of = |id: &PartId| self.tabs_shown_on(page).find(|(part, _)| part == id);
        self.used.iter().find_map(of).map(|(_, content)| content)
    }

    /// The content there for one act that shows beside page `page`.
    pub fn passing_on(&self, page: &str) -> Option<&T> {
        self.all_passing_on(page).next()
    }

    /// Every content there for one act that stands on page `page`, the one
    /// that shows first.
    pub fn all_passing_on(&self, page: &str) -> impl Iterator<Item = &T> {
        let last_first = self.passing.iter().rev();
        last_first.filter(move |c| c.stands_on(page))
    }

    /// Everything that shows beside page `page`: the tabs' contents, then
    /// what is there for one act.
    pub fn shown_on(&self, page: &str) -> impl Iterator<Item = &T> {
        let tabs = self.tabs_shown_on(page).map(|(_, content)| content);
        tabs.chain(self.passing_on(page))
    }

    /// Where there is no room for the tabs and what is there for one act:
    /// whether the tabs show, asked for last.
    pub fn tabs_last(&self) -> bool {
        self.tabs_last
    }

    /// Content `name`, showing or not.
    pub fn get(&self, name: &str) -> Option<&T> {
        let mut passing = self.passing.iter().chain(&self.held);
        let passing = passing.find(|c| c.name() == name);
        passing.or_else(|| self.parts.iter().find_map(|p| p.content(name)))
    }

    /// Content `name`, to change in place.
    pub fn get_mut(&mut self, name: &str) -> Option<&mut T> {
        let tabbed = self.parts.iter_mut().flat_map(|p| p.contents.iter_mut());
        tabbed
            .chain(self.passing.iter_mut())
            .chain(self.held.iter_mut())
            .find(|c| c.name() == name)
    }

    /// Shows `content`: under the tabs when it is there for one act, else in
    /// a tab, its own where it has one, and the panel with it. A tab that
    /// comes `alone` (what a page shows of its own) leaves a hidden panel
    /// hidden but for itself. `page` is the page shown.
    pub fn show(&mut self, content: T, alone: bool, page: &str) {
        let name = content.name().to_owned();
        self.forget_news(&name);
        if content.is_passing() {
            self.tabs_last = false;
            self.passing.retain(|c| c.name() != name);
            self.passing.push(content);
            return;
        }
        let keep = !content.is_preview();
        self.show_tab(content, keep, alone, page);
    }

    /// [`Self::show`] for what a command opened, not the user: it shows in
    /// the open panel, and in a hidden one it waits. The panel stays as it
    /// is then, and has news ([`Self::has_news`]) until the user opens it.
    pub fn offer(&mut self, content: T, page: &str) {
        let name = content.name().to_owned();
        let stands = self.passing.iter().any(|c| c.name() == name);
        if self.is_open() || stands {
            return self.show(content, false, page);
        }
        self.forget_news(&name);
        if content.is_passing() {
            self.held.push(content);
            self.news.push(name);
            return;
        }
        let (was_open, alone, tabs_last) = (self.open, self.alone.clone(), self.tabs_last);
        let keep = !content.is_preview();
        self.show_tab(content, keep, false, page);
        // Tabs that show for themselves alone still do, but one it took the
        // tab of.
        self.alone = alone;
        self.alone
            .retain(|n| self.parts.iter().any(|p| p.content(n).is_some()));
        self.open = was_open && !self.alone.is_empty();
        self.tabs_last = tabs_last;
        if !self.shows(&name, page) {
            self.news.push(name);
        }
    }

    /// Whether something a command opened waits in the hidden panel.
    pub fn has_news(&self) -> bool {
        !self.news.is_empty()
    }

    /// Whether content `name` is some of that.
    pub fn waits(&self, name: &str) -> bool {
        self.news.iter().any(|n| n == name)
    }

    /// Tab `name`, just put back, has not been seen by the user.
    pub(crate) fn put_back_news(&mut self, name: &str) {
        if !self.is_open() && self.holding(name).is_some() && !self.waits(name) {
            self.news.push(name.to_owned());
        }
    }

    fn forget_news(&mut self, name: &str) {
        self.news.retain(|n| n != name);
        self.held.retain(|c| c.name() != name);
    }

    /// What is there for one act no longer waits here under `name`.
    pub(crate) fn forget_held(&mut self, name: &str) {
        if self.held.iter().any(|c| c.name() == name) {
            self.forget_news(name);
        }
    }

    /// Once the panel is open, what waited in it shows.
    pub(crate) fn show_news(&mut self) {
        if self.is_open() {
            self.news.clear();
            self.tabs_last &= self.held.is_empty();
            self.passing.append(&mut self.held);
        }
    }

    /// [`Self::show`] in a tab, kept or as merely clicked.
    pub fn show_tab(&mut self, content: T, keep: bool, alone: bool, page: &str) {
        let name = content.name().to_owned();
        self.tabs_last = true;
        let was_hidden = !self.open || !self.alone.is_empty();
        if !alone {
            self.alone.clear();
        } else if was_hidden && !self.alone.contains(&name) {
            self.alone.push(name.clone());
        }
        // Its tab stays in the part the user has it in.
        self.select(&name);
        let id = match self.part_of(&name).or_else(|| self.opens_in(page)) {
            Some(at) => {
                self.parts[at].put(content, keep);
                self.parts[at].id
            }
            None => {
                let id = self.new_id();
                self.parts.push(Part::with(content, keep, id, 1.));
                id
            }
        };
        self.uses(id);
        // One it took the tab of is gone.
        let parts = &self.parts;
        self.alone
            .retain(|n| parts.iter().any(|p| p.content(n).is_some()));
        self.open = true;
    }

    /// Brings content `name` forward, if it is open: its tab, with the tabs
    /// showing, or over what else is there for one act.
    pub fn select(&mut self, name: &str) {
        if let Some(at) = self.held.iter().position(|c| c.name() == name) {
            self.passing.push(self.held.remove(at));
        }
        self.news.retain(|n| n != name);
        if let Some(at) = self.passing.iter().position(|c| c.name() == name) {
            let content = self.passing.remove(at);
            self.passing.push(content);
            self.tabs_last = false;
        }
        if let Some(at) = self.part_of(name) {
            self.parts[at].tabs.show(name.to_owned(), false, None);
            self.uses(self.parts[at].id);
            self.open = true;
            self.tabs_last = true;
            if !self.alone.iter().any(|n| n == name) {
                self.alone.clear();
            }
        }
    }

    /// Keeps the tab of content `name`: the next one clicked opens beside
    /// it. Whether that changed it.
    pub fn keep(&mut self, name: &str) -> bool {
        let part = self.parts.iter_mut().find(|p| p.is_preview(name));
        part.map(|p| p.tabs.keep(&name.to_owned())).is_some()
    }

    /// Shows or hides the tabs. What is there for one act stays: the shell
    /// closes it first.
    pub fn set_open(&mut self, open: bool) {
        self.open = open;
        self.tabs_last |= open;
        self.alone.clear();
    }

    /// Takes what is there for one act, for another panel to have.
    pub(crate) fn take_passing(&mut self) -> Vec<T> {
        std::mem::take(&mut self.passing)
    }

    pub(crate) fn put_passing(&mut self, passing: Vec<T>) {
        self.passing = passing;
    }

    /// Content `name` is the same thing as `to`: its tab is `to`'s, or goes
    /// where `to` has one, which then shows where it did.
    pub fn give_way(&mut self, name: &str, to: T) {
        let Some(at) = self.part_of(name) else {
            return;
        };
        let (new, was_kept) = (to.name().to_owned(), !self.is_preview(name));
        if new == name {
            let part = &mut self.parts[at];
            part.contents.retain(|c| c.name() != name);
            part.contents.push(to);
            return;
        }
        let is_front = self.parts[at]
            .tabs
            .recent()
            .first()
            .is_some_and(|k| k == name);
        let Some(there) = self.part_of(&new) else {
            let part = &mut self.parts[at];
            part.contents.retain(|c| c.name() != name);
            part.contents.push(to);
            part.tabs.rename(&name.to_owned(), new.clone());
            let named = self.alone.iter_mut().chain(&mut self.news);
            for named in named.filter(|n| *n == name) {
                named.clone_from(&new);
            }
            return;
        };
        if is_front {
            self.parts[there].tabs.show(new.clone(), false, None);
        }
        if was_kept {
            self.keep(&new);
        }
        self.remove(name);
    }

    /// Closes content `name`: of tabs, the one shown before it shows. The
    /// tabs hide when none is left, or when the last they were opened for
    /// alone closes.
    pub fn remove(&mut self, name: &str) {
        self.forget_news(name);
        self.passing.retain(|c| c.name() != name);
        if self.part_of(name).is_none() {
            return;
        }
        for part in &mut self.parts {
            part.close(name);
        }
        self.drop_empty();
        let was_alone = self.alone.iter().any(|n| n == name);
        self.alone.retain(|n| n != name);
        if self.parts.is_empty() || (was_alone && self.alone.is_empty()) {
            self.set_open(false);
        }
    }

    /// Content `name` shows beside page `page`.
    pub fn shows(&self, name: &str, page: &str) -> bool {
        self.shown_on(page).any(|c| c.name() == name)
    }

    /// Whether content of page `lender` shows beside page `page`.
    pub fn lends(&self, lender: &str, page: &str) -> bool {
        self.shown_on(page).any(|c| c.page() == lender)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Content by its name; its page, when it stands on that one alone;
    /// whether it is there for one act.
    struct Content(&'static str, Option<&'static str>, bool);
    impl Named for Content {
        fn name(&self) -> &str {
            self.0
        }
        fn page(&self) -> &str {
            self.0.split('/').next().unwrap_or_default()
        }
        fn stands_on(&self, shown: &str) -> bool {
            self.1.is_none_or(|page| page == shown)
        }
        fn is_passing(&self) -> bool {
            self.2
        }
    }
    const FILES: Content = Content("files/files", None, false);
    const ISSUES: Content = Content("issue/list", None, false);
    const TEXT: Content = Content("relays/text", Some("relays"), false);
    const CARD: Content = Content("relays/card", Some("relays"), true);
    const SEND: Content = Content("sessions/send", None, true);

    fn tabs(parts: &Parts<Content>) -> Vec<&str> {
        let tabs = parts.parts.iter().flat_map(|p| p.tabs_on(""));
        tabs.map(|c| c.0).collect()
    }
    fn shown<'a>(parts: &'a Parts<Content>, page: &'a str) -> Vec<&'a str> {
        parts.shown_on(page).map(|c| c.0).collect()
    }

    #[test]
    fn what_is_opened_stays_in_tabs_and_closing_one_shows_the_one_before() {
        let mut parts = Parts::default();
        // Asked for with nothing in it, it shows, with nothing on it.
        parts.set_open(true);
        assert!(parts.tabs_stand_open("") && shown(&parts, "").is_empty());
        parts.show(SEND, false, "");
        parts.remove("sessions/send");
        assert!(parts.open, "no tab closed");
        parts.show(FILES, false, "");
        parts.show(ISSUES, false, "");
        assert_eq!(shown(&parts, ""), ["issue/list"]);
        assert!(parts.lends("issue", "") && !parts.lends("files", ""));
        // Shown again, a content comes forward where its tab stands.
        parts.show(FILES, false, "");
        assert_eq!(tabs(&parts), ["files/files", "issue/list"]);
        parts.select("issue/list");
        parts.remove("issue/list");
        assert!(parts.shows("files/files", ""));
        // Hidden, it keeps its tabs, and shows as it was left.
        parts.show(ISSUES, false, "");
        parts.set_open(false);
        assert!(!parts.shows("issue/list", "") && !parts.lends("issue", ""));
        parts.set_open(true);
        assert!(parts.shows("issue/list", ""));
        assert_eq!(tabs(&parts), ["files/files", "issue/list"]);
        parts.remove("issue/list");
        parts.remove("files/files");
        assert!(!parts.open && shown(&parts, "").is_empty());
    }

    /// What a command opens leaves the panel as the user has it: hidden, it
    /// waits there until the user opens the panel; open, it shows.
    #[test]
    fn what_a_command_opens_waits_in_a_hidden_panel() {
        let mut parts = Parts::default();
        parts.offer(FILES, "");
        parts.offer(SEND, "");
        parts.show_news();
        assert!(shown(&parts, "").is_empty() && !parts.tabs_stand_open(""));
        assert_eq!(tabs(&parts), ["files/files"]);
        assert!(parts.has_news() && parts.waits("sessions/send"));
        parts.set_open(true);
        parts.show_news();
        assert_eq!(shown(&parts, ""), ["files/files", "sessions/send"]);
        assert!(!parts.has_news());
        // Open, it shows what it is given.
        parts.offer(ISSUES, "");
        assert_eq!(shown(&parts, "")[0], "issue/list");
        assert!(!parts.has_news());
        // Send alone beside the hidden tabs is no open panel: a tab would
        // stay once Send is gone.
        parts.set_open(false);
        parts.offer(FILES, "");
        assert_eq!(shown(&parts, ""), ["sessions/send"]);
        assert!(parts.waits("files/files"));
        // The user opens it themselves, or it closes: nothing waits.
        parts.remove("files/files");
        assert!(!parts.has_news());
        parts.remove("sessions/send");
        parts.offer(SEND, "");
        parts.show(SEND, false, "");
        assert!(!parts.has_news());
        parts.set_open(true);
        parts.show_news();
        assert_eq!(shown(&parts, ""), ["issue/list", "sessions/send"]);
        assert_eq!(parts.passing.len(), 1, "one Send, not two");
    }

    /// A tab that opened the hidden panel for its own page alone stays the
    /// only one that does: elsewhere the panel is hidden, and it waits.
    #[test]
    fn what_a_command_opens_leaves_a_page_its_own_tab() {
        let mut parts = Parts::default();
        parts.show(TEXT, true, "relays");
        parts.offer(FILES, "relays");
        assert!(parts.tabs_stand_open("relays") && !parts.tabs_stand_open("sessions"));
        assert!(parts.shows("files/files", "relays") && !parts.has_news());
        parts.offer(ISSUES, "sessions");
        assert!(!parts.tabs_stand_open("sessions"));
        assert!(parts.has_news());
        parts.remove("relays/text");
        assert!(!parts.tabs_stand_open("relays"));
    }

    /// The parts from the top: their tabs, the shown one's first.
    fn columns(parts: &Parts<Content>) -> Vec<Vec<&str>> {
        let recent = |p: &Part<Content>| -> Vec<&str> {
            let names = p.tabs.recent().iter();
            names.filter_map(|n| p.content(n)).map(|c| c.0).collect()
        };
        parts.parts.iter().map(recent).collect()
    }

    #[test]
    fn parts_share_the_height_and_none_is_under_the_least() {
        assert_eq!(heights(&[1., 1.], 800., 200.), [400., 400.]);
        assert_eq!(heights(&[0.9, 0.1], 800., 200.), [600., 200.]);
        assert_eq!(
            heights(&[0.5, 0.4, 0.1], 900., 200.),
            [700. * 0.5 / 0.9, 700. * 0.4 / 0.9, 200.]
        );
        // No room for the least of each: they share what there is.
        assert_eq!(heights(&[0.9, 0.1], 300., 200.), [150., 150.]);
        assert_eq!(heights(&[], 300., 200.), Vec::<f32>::new());
    }

    #[test]
    fn a_tab_is_put_above_or_below_and_what_is_clicked_opens_in_the_other_part() {
        const ONE: Content = Content("files/one", None, false);
        const TWO: Content = Content("files/two", None, false);
        let mut parts = Parts::default();
        parts.show(ISSUES, false, "");
        let top = parts.parts[0].id();
        assert!(
            !parts.can_split("issue/list", top, ""),
            "it has the part alone"
        );
        parts.show(FILES, false, "");
        parts.split("files/files", top, Beside::Below, "");
        assert_eq!(columns(&parts), [["issue/list"], ["files/files"]]);
        assert_eq!(parts.parts[0].share(), parts.parts[1].share());
        // Clicked in the upper one, a file opens in the lower; from there
        // the next opens in the upper.
        let low = parts.parts[1].id();
        parts.act_in(Some(top));
        parts.show(ONE, false, "");
        assert_eq!(shown(&parts, ""), ["issue/list", "files/one"]);
        parts.act_in(Some(low));
        parts.show(TWO, false, "");
        assert_eq!(shown(&parts, ""), ["files/two", "files/one"]);
        // From the page beside, the one last used takes it.
        parts.act_in(Some(low));
        parts.act_in(None);
        parts.show(Content("files/three", None, false), false, "");
        assert_eq!(shown(&parts, ""), ["files/two", "files/three"]);
        // A third part above the lower one, and its height is dragged.
        parts.split("files/one", low, Beside::Above, "");
        let mid = parts.parts[1].id();
        assert_eq!(parts.parts.len(), 3);
        let half = parts.parts[1].share() + parts.parts[2].share();
        parts.share_out(&[(mid, 300.), (low, 100.)]);
        assert_eq!(parts.parts[1].share(), half * 0.75);
        let whole: f32 = parts.parts.iter().map(Part::share).sum();
        assert_eq!(whole, 1.);
        // Too low a window has the part last used alone. Over Send as many
        // stay as fit: the one it was opened from, and the one used before.
        let all = [top, mid, low];
        assert_eq!(parts.fitting(&all, 600., 200., false), all);
        assert_eq!(parts.fitting(&all, 599., 200., false), [mid]);
        for part in [top, low, mid] {
            parts.act_in(Some(part));
        }
        parts.show(SEND, false, "");
        assert_eq!(parts.fitting(&all, 500., 200., true), [mid, low]);
        assert_eq!(parts.fitting(&all, 300., 200., true), [mid]);
        // What is opened meanwhile goes where it is seen, though that part
        // was used longer ago.
        parts.act_in(Some(top));
        parts.act_in(Some(low));
        parts.set_gave_way(vec![top]);
        parts.show(Content("files/four", None, false), false, "");
        assert_eq!(shown(&parts, "")[1], "files/four");
        parts.remove("files/four");
        // A tab asked for brings its part back.
        parts.set_gave_way(Vec::new());
        parts.select("issue/list");
        assert!(parts.fitting(&all, 500., 200., true).contains(&top));
        parts.remove("sessions/send");
        parts.act_in(Some(mid));
        parts.act_in(None);
        // Moved into another part it shows there, and its own part goes.
        parts.move_to("files/one", top);
        assert_eq!(parts.parts.len(), 2);
        assert_eq!(shown(&parts, "")[0], "files/one");
        assert_eq!(parts.last_shown_on("").map(|c| c.0), Some("files/one"));
        // A part goes with its last tab.
        for name in ["files/three", "files/files"] {
            parts.remove(name);
        }
        assert_eq!(parts.parts.len(), 1);
        assert!(parts.open);
    }

    #[test]
    fn what_is_opened_again_leaves_what_it_is_opened_from_in_view() {
        let mut parts = Parts::default();
        parts.show(ISSUES, false, "");
        parts.show(FILES, false, "");
        parts.show(TEXT, false, "relays");
        let top = parts.parts[0].id();
        parts.split("relays/text", top, Beside::Below, "relays");
        // On its page, the file behind the issue comes up in the other part.
        parts.select("issue/list");
        parts.act_in(Some(top));
        parts.bring("files/files", "relays");
        assert_eq!(shown(&parts, "relays"), ["issue/list", "files/files"]);
        // Elsewhere a part with nothing to show there takes nothing.
        parts.remove("files/files");
        parts.act_in(Some(top));
        parts.show(FILES, false, "sessions");
        assert_eq!(shown(&parts, "sessions"), ["files/files"]);
        assert_eq!(tabs(&parts), ["issue/list", "files/files"]);
        // Shown by its own key, a tab stays where the user has it.
        let at = parts.holding("files/files");
        parts.select("issue/list");
        parts.act_in(at);
        parts.show(FILES, false, "sessions");
        assert_eq!(parts.holding("files/files"), at);
        // The user's own press on a tab leaves it where it is.
        parts.act_in(Some(top));
        parts.select("issue/list");
        assert_eq!(shown(&parts, "relays"), ["issue/list", "relays/text"]);
    }

    #[test]
    fn a_tab_alone_in_its_part_on_a_page_makes_no_part_there() {
        let mut parts = Parts::default();
        parts.show(ISSUES, false, "");
        parts.show(TEXT, false, "relays");
        let top = parts.parts[0].id();
        assert!(!parts.can_split("issue/list", top, "sessions"));
        assert!(parts.can_split("issue/list", top, "relays"));
        assert_eq!(parts.count_split("issue/list", "relays"), 2);
        parts.show(FILES, false, "relays");
        parts.split("files/files", top, Beside::Below, "relays");
        // Taken from a part that keeps none, the count stays.
        assert_eq!(parts.count_split("files/files", "relays"), 2);
        assert_eq!(parts.count_split("issue/list", "relays"), 3);
    }

    #[test]
    fn a_page_showing_its_own_text_opens_a_hidden_panel_there_alone() {
        let mut parts = Parts::default();
        parts.show(ISSUES, false, "");
        parts.set_open(false);
        parts.show(TEXT, true, "");
        assert_eq!(shown(&parts, "relays"), ["relays/text"]);
        assert!(shown(&parts, "sessions").is_empty());
        parts.remove("relays/text");
        assert!(shown(&parts, "relays").is_empty());
        // Of two hidden parts, only the one it is in shows.
        parts.show(FILES, false, "");
        parts.split("files/files", parts.parts[0].id(), Beside::Below, "");
        parts.set_open(false);
        parts.show(TEXT, true, "relays");
        assert_eq!(shown(&parts, "relays"), ["relays/text"]);
        parts.remove("relays/text");
        parts.remove("files/files");
        parts.set_open(false);
        // Given a part of its own by the user, both are open.
        parts.show(TEXT, true, "relays");
        let part = parts.holding("relays/text").expect("its part");
        parts.split("relays/text", part, Beside::Below, "relays");
        parts.select("relays/text");
        assert_eq!(shown(&parts, "relays"), ["issue/list", "relays/text"]);
        parts.remove("relays/text");
        parts.set_open(false);
        // The user takes up what was hidden: it is open everywhere.
        parts.show(TEXT, true, "");
        parts.select("issue/list");
        parts.remove("relays/text");
        assert_eq!(shown(&parts, "sessions"), ["issue/list"]);
    }

    #[test]
    fn what_is_there_for_one_act_stands_under_the_tabs_and_leaves_them() {
        let mut parts = Parts::default();
        parts.show(ISSUES, false, "");
        parts.show(FILES, false, "");
        parts.show(SEND, true, "");
        assert_eq!(shown(&parts, ""), ["files/files", "sessions/send"]);
        assert_eq!(tabs(&parts), ["issue/list", "files/files"]);
        assert!(!parts.tabs_last());
        // Another tab above leaves it as it is.
        parts.select("issue/list");
        assert_eq!(shown(&parts, ""), ["issue/list", "sessions/send"]);
        assert!(parts.tabs_last());
        parts.remove("sessions/send");
        assert_eq!(shown(&parts, ""), ["issue/list"]);
        // From a hidden panel it shows alone, and the tabs stay hidden.
        parts.set_open(false);
        parts.show(SEND, true, "");
        assert_eq!(shown(&parts, ""), ["sessions/send"]);
        parts.remove("sessions/send");
        assert!(shown(&parts, "").is_empty());
        assert_eq!(tabs(&parts), ["issue/list", "files/files"]);
    }

    #[test]
    fn the_next_one_clicked_takes_the_tab_until_it_is_kept() {
        struct Clicked(&'static str, bool);
        impl Named for Clicked {
            fn name(&self) -> &str {
                self.0
            }
            fn page(&self) -> &str {
                "issue"
            }
            fn is_preview(&self) -> bool {
                self.1
            }
        }
        let open = |parts: &Parts<Clicked>| -> Vec<&str> {
            parts.parts[0].tabs_on("").map(|c| c.0).collect()
        };
        let mut parts = Parts::default();
        parts.show(Clicked("list", false), false, "");
        for name in ["one", "two", "three"] {
            parts.show(Clicked(name, true), false, "");
        }
        assert_eq!(open(&parts), ["list", "three"]);
        assert!(parts.get("one").is_none(), "what gave way is dropped");
        // Coming back to its tab does not keep it; asking to does.
        parts.select("list");
        parts.select("three");
        assert!(parts.parts[0].is_preview("three"));
        assert!(parts.keep("three") && !parts.keep("three"));
        parts.show(Clicked("four", true), false, "");
        assert_eq!(open(&parts), ["list", "three", "four"]);
        // Opened on purpose where it was only clicked, it is kept.
        parts.show(Clicked("four", false), false, "");
        parts.show(Clicked("five", true), false, "");
        assert_eq!(open(&parts), ["list", "three", "four", "five"]);
        // Kept, it stays so in the part it is moved to; one put there while
        // merely clicked is kept by that.
        let top = parts.parts[0].id();
        parts.split("three", top, Beside::Below, "");
        parts.split("five", top, Beside::Below, "");
        parts.move_to("five", parts.parts[2].id());
        for name in ["three", "five"] {
            assert!(!parts.is_preview(name), "{name}");
        }
    }

    #[test]
    fn a_card_is_there_after_send_and_after_the_panel_hid_beside_another_page() {
        let mut parts = Parts::default();
        parts.show(CARD, true, "");
        parts.show(SEND, true, "");
        assert_eq!(shown(&parts, "relays"), ["sessions/send"]);
        parts.remove("sessions/send");
        assert_eq!(shown(&parts, "relays"), ["relays/card"]);
        assert!(shown(&parts, "sessions").is_empty());
        parts.show(ISSUES, false, "");
        parts.set_open(false);
        assert_eq!(shown(&parts, "relays"), ["relays/card"]);
    }
}
