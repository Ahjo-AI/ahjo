//! The reader: one page, set for reading.
//!
//! The kit's document draws the page's text; this sets it in reading type (a
//! wider leading, a measure that stops long lines, headings that step down
//! clearly) rather than the chrome's sizes. The page's title is its first
//! heading, or its name where it has none. A link is coloured by the subject
//! it leads into, the same hue as that subject's stars, so the prose says
//! where in the sky each link goes, and pointing at one lights its star.

use crate::app::{BrainApp, Data};
use crate::brain::{Read, Shown, is_away};
use crate::corpus;
use crate::draft::{self, Draft};
use crate::front;
use crate::tokens::{self, reader as r};
use ahjo_app_kit::Error;
use ahjo_app_kit::link::server::off;
use ahjo_app_kit::theme::{FAMILY, Theme, alpha, theme};
use ahjo_app_kit::widgets::document::{Document, DocumentEvent, Kind, Look, Page};
use ahjo_app_kit::widgets::{kit, pane};
use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, Hsla, IntoElement, ParentElement, Render,
    ScrollHandle, Subscription, WeakEntity, Window, div, prelude::*, px,
};
use std::rc::Rc;

/// A document, and the scroll area it stands in.
#[derive(Clone)]
pub struct Paper {
    pub document: Entity<Document>,
    pub scroll: ScrollHandle,
}

impl Paper {
    pub fn new(cx: &mut App) -> Paper {
        let scroll = ScrollHandle::new();
        Paper {
            document: cx.new(|cx| Document::new(cx).in_scroll(&scroll)),
            scroll,
        }
    }
}

pub struct Reader {
    app: WeakEntity<BrainApp>,
    data: Option<Rc<Data>>,
    page: Option<usize>,
    /// The page's words, once `read`; or why they did not read.
    pub(crate) paper: Paper,
    read: Option<Result<(), Error>>,
    /// The page as it was read, which says where its links lead.
    shown: Option<Rc<Shown>>,
    asked: u64,
    /// The body's size as zoomed (`ahjo_app_kit::zoom`); the rest of the
    /// page and its measure follow it.
    text: f32,
    /// The page's summary, as its header had it when it was last drawn.
    summary: String,
    _heard: Subscription,
}

/// A page read from the brain, for the app to have typed in.
pub struct Arrived {
    pub shown: Rc<Shown>,
    /// It is as kept here, its home being away.
    pub is_kept: bool,
    pub draft: Option<Draft>,
    pub page: Page,
}

impl Reader {
    pub fn new(app: WeakEntity<BrainApp>, cx: &mut Context<Self>) -> Reader {
        let paper = Paper::new(cx);
        Reader {
            app,
            data: None,
            page: None,
            _heard: Self::hears(&paper, cx),
            paper,
            read: None,
            shown: None,
            asked: 0,
            text: r::BODY,
            summary: String::new(),
        }
    }

    fn hears(paper: &Paper, cx: &mut Context<Self>) -> Subscription {
        cx.subscribe(&paper.document, |me, _, e, cx| me.heard(e, cx))
    }

    fn put(&mut self, paper: Paper, cx: &mut Context<Self>) {
        self._heard = Self::hears(&paper, cx);
        self.paper = paper;
        cx.notify();
    }

    /// A link pointed at lights its page's star; one followed opens its
    /// page, or the browser.
    fn heard(&mut self, e: &DocumentEvent, cx: &mut Context<Self>) {
        let app = self.app.clone();
        // The app may turn the reader's page, so it hears of it after.
        match e {
            DocumentEvent::PointsAt(link) => {
                let page = match link.as_ref().map(|link| self.target(link)) {
                    Some(Target::Page(p)) => Some(p),
                    _ => None,
                };
                cx.defer(move |cx| {
                    let _ = app.update(cx, |app, cx| app.point_at_link(page, cx));
                });
            }
            DocumentEvent::OpenLink(link) => match self.target(link) {
                Target::Page(p) => cx.defer(move |cx| {
                    let _ = app.update(cx, |app, cx| app.open(p, cx));
                }),
                Target::Web(url) => cx.open_url(&url),
                Target::Nowhere => {}
            },
            DocumentEvent::Chosen | DocumentEvent::Changed | DocumentEvent::Leaves { .. } => {}
        }
    }

    /// Reads the page at `text` pixels for the body.
    pub fn set_text(&mut self, text: f32, cx: &mut Context<Self>) {
        if self.text != text {
            self.text = text;
            cx.notify();
        }
    }

    /// How much the page is zoomed from its own sizes.
    fn k(&self) -> f32 {
        self.text / r::BODY
    }

    /// Moves the page by `by` pixels (down above zero), as far as it goes.
    pub fn scroll_by(&mut self, by: f32, cx: &mut Context<Self>) {
        let most = f32::from(self.paper.scroll.max_offset().y);
        let at = f32::from(self.paper.scroll.offset().y);
        let to = (at - by).clamp(-most, 0.);
        if to != at {
            self.paper.scroll.set_offset(gpui::point(px(0.), px(to)));
            cx.notify();
        }
    }

    /// Moves the page by `pages` of what the sheet shows, keeping a line
    /// of the last in view.
    pub fn scroll_pages(&mut self, pages: f32, cx: &mut Context<Self>) {
        let seen = f32::from(self.paper.scroll.bounds().size.height);
        let step = (seen - r::BODY_LINE * self.k() * 2.).max(r::BODY_LINE);
        self.scroll_by(step * pages, cx);
    }

    /// What an arrow key moves the page: two lines of the body.
    pub fn arrow_step(&self) -> f32 {
        r::BODY_LINE * self.k() * 2.
    }

    /// To the page's top, or its end.
    pub fn scroll_end(&mut self, end: bool, cx: &mut Context<Self>) {
        let most = f32::from(self.paper.scroll.max_offset().y);
        self.paper
            .scroll
            .set_offset(gpui::point(px(0.), px(if end { -most } else { 0. })));
        cx.notify();
    }

    /// Shows `page`, reading it from the brain; one shown already stays as
    /// it is until it is read again. `left` is the paper of one that was
    /// left with words not in the brain yet.
    pub fn show(
        &mut self,
        data: Rc<Data>,
        page: usize,
        left: Option<Paper>,
        cx: &mut Context<Self>,
    ) {
        let path = &data.corpus.pages[page].path;
        let is_same = self.path().is_some_and(|it| it == path);
        self.page = Some(page);
        self.data = Some(data);
        if !is_same || left.is_some() {
            self.read = left.is_some().then_some(Ok(()));
            self.shown = None;
            let paper = left.unwrap_or_else(|| Paper::new(cx));
            self.put(paper, cx);
        }
        cx.notify();
        self.ask(cx);
    }

    /// No page is shown.
    pub fn clear(&mut self) {
        self.page = None;
        self.asked += 1;
    }

    /// The path of the page shown.
    fn path(&self) -> Option<&str> {
        Some(&self.data.as_ref()?.corpus.pages.get(self.page?)?.path)
    }

    /// Reads the page shown again, as the brain holds it. Until it is here
    /// the page stays as it was.
    pub fn ask(&mut self, cx: &mut Context<Self>) {
        let (Some(data), Some(path)) = (&self.data, self.path().map(str::to_owned)) else {
            return;
        };
        self.asked += 1;
        let asked = self.asked;
        let brain = data.brain.clone();
        let read = off(async move {
            let read = brain.read(&path).await?;
            let kept = (brain.folder()).and_then(|folder| draft::read_draft(folder, &path));
            Ok((read, kept))
        });
        let app = self.app.clone();
        cx.spawn(async move |me, cx| {
            let read = read.await;
            let is_home_away = match &read {
                Ok((read, _)) => read.is_kept,
                Err(error) => is_away(error),
            };
            let arrived = me.update(cx, |me, cx| match me.asked == asked {
                true => me.take(read, cx),
                false => None,
            });
            let _ = app.update(cx, |app, cx| {
                if let Some(arrived) = arrived.ok().flatten() {
                    app.page_arrived(arrived, cx);
                }
                app.heard(is_home_away, cx)
            });
        })
        .detach();
    }

    /// The page as it was read, for its editor; or why it was not. Words on
    /// show stay when it does not read again.
    fn take(
        &mut self,
        read: Result<(Read, Option<Draft>), Error>,
        cx: &mut Context<Self>,
    ) -> Option<Arrived> {
        cx.notify();
        let was_read = matches!(self.read, Some(Ok(())));
        let (read, draft) = match read {
            Ok(read) => read,
            Err(_) if was_read => return None,
            Err(error) => {
                self.read = Some(Err(error));
                return None;
            }
        };
        let shown = Rc::new(read.shown);
        self.shown = Some(shown.clone());
        self.read = Some(Ok(()));
        let page = self.reading(cx);
        if !was_read {
            let (text, page) = (shown.text.clone(), page.clone());
            (self.paper.document).update(cx, |d, cx| d.open(text, page, cx));
        }
        Some(Arrived {
            shown,
            is_kept: read.is_kept,
            draft,
            page,
        })
    }

    /// The page this link leads to, or the web address it names.
    fn target(&self, written: &str) -> Target {
        match (&self.data, self.path()) {
            (Some(data), Some(here)) => target(data, self.shown.as_deref(), here, written),
            _ => Target::Nowhere,
        }
    }
}

/// Where the link `written` in the page at `here` leads: as its home said
/// when the page was `shown`; and one typed since, by the names the app
/// knows.
pub fn target(data: &Data, shown: Option<&Shown>, here: &str, written: &str) -> Target {
    if written.contains("://") {
        return Target::Web(written.to_string());
    }
    if let Some(page) = shown.and_then(|shown| led(data, shown, written)) {
        return Target::Page(page);
    }
    let path = written.split('#').next().unwrap_or(written);
    let page = match path.ends_with(".md") {
        true => {
            let mut parts: Vec<&str> = here.split('/').collect();
            parts.pop();
            for seg in path.split('/') {
                match seg {
                    "" | "." => {}
                    ".." => {
                        parts.pop();
                    }
                    s => parts.push(s),
                }
            }
            let joined = parts.join("/");
            let by_name = || data.corpus.resolve(&corpus::slug_of_path(&joined));
            data.corpus.by_path(&joined).or_else(by_name)
        }
        false => data.corpus.resolve(path),
    };
    page.map_or(Target::Nowhere, Target::Page)
}

/// The page that the link `written` in the page `shown` leads to.
fn led(data: &Data, shown: &Shown, written: &str) -> Option<usize> {
    let target = written.split('#').next().unwrap_or(written).trim();
    // A Markdown link writes a space as `%20`.
    let path = (shown.linked(target)).or_else(|| shown.linked(&target.replace("%20", " ")))?;
    data.corpus.by_path(path)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Page(usize),
    Web(String),
    Nowhere,
}

/// `5 min ago`, `3 h ago`, `yesterday`: how long since a file changed, in
/// nanoseconds since 1970.
pub fn since(then: u64, now: u64) -> String {
    let minutes = now.saturating_sub(then) / 60_000_000_000;
    match minutes {
        0 => "just now".into(),
        m if m < 60 => format!("{m} min ago"),
        m if m < 24 * 60 => format!("{} h ago", m / 60),
        m if m < 48 * 60 => "yesterday".into(),
        m => format!("{} days ago", m / (24 * 60)),
    }
}

/// `3 days ago`, from Julian days.
pub fn age(updated: i32, today: i32) -> String {
    match today - updated {
        d if d <= 0 => "today".into(),
        1 => "yesterday".into(),
        d if d < 30 => format!("{d} days ago"),
        d if d < 365 => match d / 30 {
            1 => "a month ago".into(),
            m => format!("{m} months ago"),
        },
        d => match d / 365 {
            1 => "a year ago".into(),
            y => format!("{y} years ago"),
        },
    }
}

/// What the line over a page's title says of it after its subject.
fn facts(page: &corpus::Page, today: i32) -> Vec<String> {
    let minutes = (page.words as f32 / 220.).ceil().max(1.) as u32;
    let kind = Some(page.kind.clone()).filter(|kind| !kind.is_empty());
    let updated = page.updated.map(|u| format!("updated {}", age(u, today)));
    (kind.into_iter().chain(updated))
        .chain([format!("{minutes} min read")])
        .collect()
}

/// A link's colour: its page's subject's, and quieter for the web and for a
/// page that is not there.
fn ink(data: &Data, to: Target, t: &Theme) -> Hsla {
    match to {
        Target::Page(p) => tokens::words(t, data.hues[data.corpus.pages[p].subject]),
        Target::Web(_) => t.text2,
        Target::Nowhere => t.dim,
    }
}

/// How the document of the page at `path` reads its text: its header out of
/// sight, and a link to a page by that page's title, in its subject's
/// colour.
pub fn page_of(data: &Rc<Data>, shown: Option<Rc<Shown>>, path: &str) -> Page {
    let leads = {
        let (data, path) = (data.clone(), path.to_owned());
        Rc::new(move |written: &str| target(&data, shown.as_deref(), &path, written))
    };
    let (names, named) = (leads.clone(), data.clone());
    let data = data.clone();
    Page {
        hides: Some(Rc::new(|text| {
            let header = text.len() - front::split(text).1.len();
            std::iter::once(0..header).collect()
        })),
        names: Some(Rc::new(move |to| match names(to) {
            Target::Page(p) => Some(named.corpus.pages[p].title.clone()),
            _ => None,
        })),
        link: Some(Rc::new(move |written, cx| {
            ink(&data, leads(written), theme(cx))
        })),
        ..Page::default()
    }
}

/// The reading type at `text` pixels for the body.
pub fn look(t: &Theme, text: f32) -> Look {
    let k = text / r::BODY;
    Look {
        line: r::BODY_LINE * k,
        code: r::CODE * k,
        title: (r::TITLE * k, r::TITLE_LINE * k),
        heads: [r::H2 * k, r::H2 * k, r::H3 * k],
        gap: r::PARA_GAP * k,
        item_gap: r::LIST_GAP * k,
        head_gap: (r::HEAD_GAP - r::PARA_GAP) * k,
        indent: r::INDENT * k,
        quote_bar: r::QUOTE_BAR,
        corner: r::RADIUS,
        ..Look::of(t, text)
    }
}

impl Reader {
    /// How the page's document is read, its summary under its title.
    fn reading(&self, cx: &Context<Self>) -> Page {
        let (Some(data), Some(path)) = (&self.data, self.path()) else {
            return Page::default();
        };
        let me = cx.weak_entity();
        Page {
            under_title: Some(Rc::new(move |_, cx| {
                let under = me.upgrade().map(|me| me.read(cx).under_title(theme(cx)));
                under.unwrap_or_else(div).into_any_element()
            })),
            ..page_of(data, self.shown.clone(), path)
        }
    }

    /// The page's words, or that it has none: on the empty line where they
    /// are typed, and while there is no such line under the title.
    fn words(&self, has_words: bool, has_line: bool, t: &Theme) -> Div {
        let words = div().relative().child(self.paper.document.clone());
        if has_words {
            return words;
        }
        let says = foot(&self.paper.document)
            .debug_selector(|| "no-words".into())
            .text_color(t.dim)
            .child("This page has no words yet.");
        words.child(match has_line {
            true => says.absolute().left_0().bottom_0(),
            false => says,
        })
    }

    /// The summary and the line that close the page's head, under its
    /// title.
    fn under_title(&self, t: &Theme) -> Div {
        let k = self.k();
        let summary = self.summary.clone();
        let hue = match (&self.data, self.page) {
            (Some(data), Some(p)) => data.hues[data.corpus.pages[p].subject],
            _ => t.divider,
        };
        div()
            .flex()
            .flex_col()
            .when(!summary.is_empty(), |d| {
                d.child(
                    div()
                        .pt(px(r::HEAD_ROW))
                        .font_family(t.ty.reading)
                        .text_size(px(r::LEDE * k))
                        .line_height(px(r::LEDE_LINE * k))
                        .text_color(t.text2)
                        .child(summary),
                )
            })
            .child(
                div()
                    .my(px(r::PART_GAP))
                    .h(px(r::RULE))
                    .bg(alpha(hue, 0.25)),
            )
    }

    /// A list of pages under the prose: where this page leads, or what
    /// leads here, each in its subject's colour.
    fn pages(&self, label: &str, list: &[usize], t: &Theme, cx: &mut Context<Self>) -> Div {
        let Some(data) = &self.data else {
            return div();
        };
        let k = self.k();
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .font_family(FAMILY)
            .text_size(px(r::LIST * k))
            .child(kit::label(t, format!("{label} · {}", list.len())).pb(px(6.)));
        for &p in list.iter().take(r::NEIGHBOURS) {
            let page = &data.corpus.pages[p];
            let hue = data.hues[page.subject];
            let app = self.app.clone();
            let app_hover = self.app.clone();
            col = col.child(
                div()
                    .id(ElementId::Name(format!("{label}-{p}").into()))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .py(px(4.))
                    .px(px(8.))
                    .mx(px(-8.))
                    .rounded(px(r::RADIUS))
                    .cursor_pointer()
                    .hover(|s| s.bg(alpha(hue, 0.08)))
                    .on_click(move |_, _, cx| {
                        let _ = app.update(cx, |app, cx| app.open(p, cx));
                    })
                    .on_hover(move |on, _, cx| {
                        let page = on.then_some(p);
                        let _ = app_hover.update(cx, |app, cx| app.point_at_link(page, cx));
                    })
                    .child(
                        div()
                            .flex_none()
                            .size(px(r::DOT))
                            .rounded(px(r::DOT))
                            .bg(hue),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(t.text)
                            .child(page.title.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(r::META * k))
                            .text_color(alpha(tokens::words(t, hue), 0.8))
                            .child(data.corpus.subjects[page.subject].name.clone()),
                    ),
            );
        }
        if list.len() > r::NEIGHBOURS {
            col = col.child(
                div()
                    .pt(px(4.))
                    .text_size(px(r::META * k))
                    .text_color(t.dim)
                    .child(format!(
                        "and {} more in the sky",
                        list.len() - r::NEIGHBOURS
                    )),
            );
        }
        let _ = cx;
        col
    }
}

impl Render for Reader {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let sheet = pane::scroll("reader")
            .size_full()
            .track_scroll(&self.paper.scroll);
        let (Some(data), Some(p)) = (self.data.clone(), self.page) else {
            return sheet;
        };
        let page = &data.corpus.pages[p];
        let hue = data.hues[page.subject];
        let k = self.k();
        let mut meta = vec![data.corpus.subjects[page.subject].name.clone()];
        meta.extend(facts(page, data.today));
        let look = look(&t, self.text);
        self.paper.document.update(cx, |d, cx| d.set_look(look, cx));
        let is_read = matches!(self.read, Some(Ok(())));
        let (has_title, has_words, has_line, summary) = {
            let d = self.paper.document.read(cx);
            let (head, _) = front::split(d.text());
            let summary = front::field(&head.fields, "summary").unwrap_or_default();
            let words = d.blocks().iter().skip(usize::from(d.has_title()));
            (
                is_read && d.has_title(),
                words
                    .clone()
                    .any(|b| b.pieces.iter().any(|p| !p.text.trim().is_empty())),
                words.last().is_some_and(|b| b.kind == Kind::Para),
                summary.to_owned(),
            )
        };
        self.summary = summary;
        let head = div()
            .flex()
            .flex_col()
            .gap(px(r::HEAD_ROW))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .font_family(FAMILY)
                    .text_size(px(r::META * k))
                    .text_color(t.dim)
                    .child(div().size(px(r::DOT)).rounded(px(r::DOT)).bg(hue))
                    .child(
                        div()
                            .text_color(tokens::words(&t, hue))
                            .child(meta[0].clone()),
                    )
                    .children(meta[1..].iter().map(|m| div().child(format!("· {m}")))),
            )
            .when(!has_title, |d| {
                d.child(
                    div()
                        .text_size(px(r::TITLE * k))
                        .line_height(px(r::TITLE_LINE * k))
                        .font_family(t.ty.display)
                        .font_weight(t.ty.display_weight)
                        .text_color(t.text)
                        .child(page.title.clone()),
                )
            });
        let body: AnyElement = match &self.read {
            None => div().text_color(t.dim).child("…").into_any_element(),
            Some(Err(e)) => div()
                .text_color(t.error)
                .child(ahjo_app_kit::widgets::select::label(
                    "page-error",
                    format!("This page did not read: {}", e.message),
                ))
                .into_any_element(),
            Some(Ok(())) => div()
                .when(has_title, |d| d.pt(px(r::HEAD_ROW)))
                .child(self.words(has_words, has_line, &t))
                .into_any_element(),
        };
        let out = data.corpus.out[p].clone();
        let inc: Vec<usize> = data.corpus.inc[p]
            .iter()
            .copied()
            .filter(|i| !out.contains(i))
            .collect();
        let column = div()
            .w_full()
            .flex_none()
            .max_w(px(r::MEASURE * k))
            .flex()
            .flex_col()
            .child(head)
            .when(!has_title, |d| d.child(self.under_title(&t)))
            .child(body)
            .when(!out.is_empty(), |d| {
                d.child(self.pages("Leads to", &out, &t, cx).pt(px(r::PART_GAP)))
            })
            .when(!inc.is_empty(), |d| {
                d.child(self.pages("Linked from", &inc, &t, cx).pt(px(r::PART_GAP)))
            });
        sheet
            .px(px(r::PAD_X))
            .pt(px(r::PAD_TOP))
            .font_family(t.ty.reading)
            .child(column)
            .child(foot(&self.paper.document).flex_1().min_h(px(r::FOOT)))
    }
}

/// What stands under the words of `document`: a press on it goes on typing
/// after the last of them.
pub fn foot(document: &Entity<Document>) -> gpui::Div {
    let document = document.clone();
    div()
        .cursor_text()
        .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
            document.update(cx, |d, cx| d.go_to_end(cx));
            window.focus(&gpui::Focusable::focus_handle(&document, cx), cx);
            window.prevent_default();
        })
}

/// How wide the reader's sheet is in a window this wide, its text zoomed
/// `k` times: a page read bigger takes more of the window, so its measure
/// stays.
pub fn sheet_width(window_width: f32, k: f32) -> f32 {
    let most = (r::MAX * k).max(r::MIN);
    let sheet = (window_width * r::SHARE * k).clamp(r::MIN, most);
    // A sliver of sky beside it is no use: then the sheet is the window.
    if window_width - sheet < r::SKY_LEAST {
        window_width
    } else {
        sheet
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_dated_as_a_person_says_it() {
        let m = 60_000_000_000;
        assert_eq!(since(0, 30_000_000_000), "just now");
        assert_eq!(since(0, 5 * m), "5 min ago");
        assert_eq!(since(0, 185 * m), "3 h ago");
        assert_eq!(since(0, 30 * 60 * m), "yesterday");
        assert_eq!(since(10 * m, 3 * 24 * 60 * m), "2 days ago");
    }

    #[test]
    fn the_sheet_fits_any_window() {
        for w in [0., 300., 600., 1456., 4000.] {
            for k in [0.6, 1., 2.] {
                let s = sheet_width(w, k);
                assert!(s <= w, "{w} gives {s}");
                assert!(s == w || w - s >= r::SKY_LEAST, "{w} leaves a sliver");
            }
        }
        assert_eq!(sheet_width(640., 1.), 640.);
        assert_eq!(sheet_width(1000., 1.), r::MIN);
        assert_eq!(sheet_width(4000., 1.), r::MAX);
        // Read bigger, the sheet widens with its measure.
        assert!(sheet_width(1920., 1.3) > sheet_width(1920., 1.));
    }

    #[test]
    fn a_page_without_a_kind_leaves_no_gap_for_it() {
        let of = |kind| {
            let read = corpus::made::of_kind(kind, corpus::made::page("sea/a.md", "A", &[]));
            facts(&corpus::Corpus::new(&[read]).pages[0], 0)
        };
        assert_eq!(of("topic"), ["topic", "1 min read"]);
        assert_eq!(of(""), ["1 min read"]);
    }

    #[test]
    fn ages_read_as_a_person_says_them() {
        assert_eq!(age(100, 100), "today");
        assert_eq!(age(99, 100), "yesterday");
        assert_eq!(age(90, 100), "10 days ago");
        assert_eq!(age(0, 75), "2 months ago");
        assert_eq!(age(0, 800), "2 years ago");
    }
}
