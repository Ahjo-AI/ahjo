//! The reader: one page, set for reading.
//!
//! The kit's document draws the page's text; this sets it in reading type (a
//! wider leading, a measure that stops long lines, headings that step down
//! clearly) rather than the chrome's sizes. The page's title is its first
//! heading, or its name where it has none. A link is coloured by the subject
//! it leads into, the same hue as that subject's stars, so the prose says
//! where in the sky each link goes, and pointing at one lights its star.

use crate::app::{BrainApp, Data};
use crate::brain::{Shown, is_away};
use crate::corpus;
use crate::front;
use crate::tokens::reader as r;
use ahjo_app_kit::Error;
use ahjo_app_kit::link::server::off;
use ahjo_app_kit::theme::{FAMILY, Theme, alpha, theme};
use ahjo_app_kit::widgets::document::{Document, DocumentEvent, Look, Page};
use ahjo_app_kit::widgets::{kit, pane};
use gpui::{
    AnyElement, Context, Div, ElementId, Entity, Hsla, IntoElement, ParentElement, Render,
    ScrollHandle, WeakEntity, Window, div, prelude::*, px,
};
use std::rc::Rc;

pub struct Reader {
    app: WeakEntity<BrainApp>,
    data: Option<Rc<Data>>,
    page: Option<usize>,
    /// The page's words, once `read`; or why they did not read.
    pub(crate) document: Entity<Document>,
    read: Option<Result<(), Error>>,
    /// The page as it was read, which says where its links lead.
    shown: Option<Rc<Shown>>,
    scroll: ScrollHandle,
    asked: u64,
    /// The body's size as zoomed (`ahjo_app_kit::zoom`); the rest of the
    /// page and its measure follow it.
    text: f32,
    /// The page as it is being written (its title and summary), shown
    /// live instead of as the brain last read it.
    live: Option<(String, String)>,
}

impl Reader {
    pub fn new(app: WeakEntity<BrainApp>, cx: &mut Context<Self>) -> Reader {
        let scroll = ScrollHandle::new();
        let document = cx.new(|cx| Document::new(cx).in_scroll(&scroll));
        cx.subscribe(&document, |me, _, e, cx| me.heard(e, cx))
            .detach();
        Reader {
            app,
            data: None,
            page: None,
            document,
            read: None,
            shown: None,
            scroll,
            asked: 0,
            text: r::BODY,
            live: None,
        }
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
            DocumentEvent::Chosen => {}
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
        let most = f32::from(self.scroll.max_offset().y);
        let at = f32::from(self.scroll.offset().y);
        let to = (at - by).clamp(-most, 0.);
        if to != at {
            self.scroll.set_offset(gpui::point(px(0.), px(to)));
            cx.notify();
        }
    }

    /// Moves the page by `pages` of what the sheet shows, keeping a line
    /// of the last in view.
    pub fn scroll_pages(&mut self, pages: f32, cx: &mut Context<Self>) {
        let seen = f32::from(self.scroll.bounds().size.height);
        let step = (seen - r::BODY_LINE * self.k() * 2.).max(r::BODY_LINE);
        self.scroll_by(step * pages, cx);
    }

    /// What an arrow key moves the page: two lines of the body.
    pub fn arrow_step(&self) -> f32 {
        r::BODY_LINE * self.k() * 2.
    }

    /// To the page's top, or its end.
    pub fn scroll_end(&mut self, end: bool, cx: &mut Context<Self>) {
        let most = f32::from(self.scroll.max_offset().y);
        self.scroll
            .set_offset(gpui::point(px(0.), px(if end { -most } else { 0. })));
        cx.notify();
    }

    /// Shows `page`, reading it from the brain.
    pub fn show(&mut self, data: Rc<Data>, page: usize, cx: &mut Context<Self>) {
        if self.page == Some(page) && self.data.as_ref().is_some_and(|d| Rc::ptr_eq(d, &data)) {
            return;
        }
        self.page = Some(page);
        self.data = Some(data);
        self.read = None;
        self.shown = None;
        self.live = None;
        self.scroll.set_offset(gpui::point(px(0.), px(0.)));
        cx.notify();
        self.ask(cx);
    }

    /// Reads the page shown again, as the brain holds it. Until it is here
    /// the page stays as it was.
    pub fn reread(&mut self, cx: &mut Context<Self>) {
        self.ask(cx);
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        let (Some(data), Some(page)) = (self.data.clone(), self.page) else {
            return;
        };
        self.asked += 1;
        let asked = self.asked;
        let path = data.corpus.pages[page].path.clone();
        let brain = data.brain.clone();
        let read = off(async move { brain.read(&path).await });
        cx.spawn(async move |me, cx| {
            let read = read.await;
            let is_home_away = match &read {
                Ok(read) => read.is_kept,
                Err(error) => is_away(error),
            };
            let _ = me.update(cx, |me, cx| {
                if me.asked == asked {
                    me.take(read.map(|read| read.shown), cx);
                }
                let _ = me.app.update(cx, |app, cx| app.heard(is_home_away, cx));
            });
        })
        .detach();
    }

    /// The page as it was read, or why it was not.
    fn take(&mut self, read: Result<Shown, Error>, cx: &mut Context<Self>) {
        self.live = None;
        self.shown = None;
        let again = matches!(self.read, Some(Ok(())));
        self.read = Some(read.map(|shown| {
            let shown = Rc::new(shown);
            self.shown = Some(shown.clone());
            let page = self.reading(Some(shown.clone()), cx);
            let text = shown.text.clone();
            self.document.update(cx, |d, cx| match again {
                true => {
                    d.set_page(page, cx);
                    d.set(text, cx);
                }
                false => d.open(text, page, cx),
            });
        }));
        cx.notify();
    }

    /// Shows the page read as `text` says it, as it is being written: its
    /// title, summary and body, where the page was scrolled to.
    pub fn preview(&mut self, text: String, cx: &mut Context<Self>) {
        let (Some(data), Some(page)) = (self.data.clone(), self.page) else {
            return;
        };
        // What the brain is still reading is older than this.
        self.asked += 1;
        let (head, body) = front::split(&text);
        let slug = &data.corpus.pages[page].slug;
        let title = front::heading(body).unwrap_or(slug).to_owned();
        let summary = front::field(&head.fields, "summary").unwrap_or_default();
        let first = self.live.replace((title, summary.to_owned())).is_none();
        let page = first.then(|| self.reading(None, cx));
        let again = matches!(self.read, Some(Ok(())));
        self.read = Some(Ok(()));
        self.document.update(cx, |d, cx| match (page, again) {
            (Some(page), false) => d.open(text, page, cx),
            (page, _) => {
                if let Some(page) = page {
                    d.set_page(page, cx);
                }
                d.set(text, cx);
            }
        });
        cx.notify();
    }

    /// The page this link leads to, or the web address it names.
    fn target(&self, written: &str) -> Target {
        let Some(data) = &self.data else {
            return Target::Nowhere;
        };
        if written.contains("://") {
            return Target::Web(written.to_string());
        }
        // As it is being written, only the names the app knows can tell; as it
        // was read, its home said where each leads.
        if self.live.is_none()
            && let Some(shown) = &self.shown
        {
            return led(data, shown, written).map_or(Target::Nowhere, Target::Page);
        }
        let path = written.split('#').next().unwrap_or(written);
        if path.ends_with(".md") {
            let here = self
                .page
                .map(|p| data.corpus.pages[p].path.as_str())
                .unwrap_or("");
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
            if let Some(p) = data.corpus.by_path(&joined) {
                return Target::Page(p);
            }
            return data
                .corpus
                .resolve(&corpus::slug_of_path(&joined))
                .map_or(Target::Nowhere, Target::Page);
        }
        data.corpus
            .resolve(path)
            .map_or(Target::Nowhere, Target::Page)
    }
}

/// The page that the link `written` in the page `shown` leads to.
fn led(data: &Data, shown: &Shown, written: &str) -> Option<usize> {
    let target = written.split('#').next().unwrap_or(written).trim();
    // A Markdown link writes a space as `%20`.
    let path = (shown.linked(target)).or_else(|| shown.linked(&target.replace("%20", " ")))?;
    data.corpus.by_path(path)
}

#[derive(Clone, Debug, PartialEq)]
enum Target {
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

impl Reader {
    fn hue_of(&self, page: usize, t: &Theme) -> Hsla {
        match &self.data {
            Some(d) => crate::tokens::words(t, d.hues[d.corpus.pages[page].subject]),
            None => t.text2,
        }
    }

    /// A link's colour: its page's subject's, and quieter for the web and
    /// for a page that is not there.
    fn ink(&self, written: &str, t: &Theme) -> Hsla {
        match self.target(written) {
            Target::Page(p) => self.hue_of(p, t),
            Target::Web(_) => t.text2,
            Target::Nowhere => t.dim,
        }
    }

    /// The page in reading type, zoomed.
    fn look(&self, t: &Theme) -> Look {
        let k = self.k();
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
            ..Look::of(t, self.text)
        }
    }

    /// How a page's document is read: its header out of sight, a link to a
    /// page by that page's title, coloured by its subject. `shown` is the
    /// page as it was read; without it, as it is being written.
    fn reading(&self, shown: Option<Rc<Shown>>, cx: &Context<Self>) -> Page {
        let data = self.data.clone();
        let header = (shown.as_ref()).map(|s| s.text.len() - s.body().len());
        let (me, under) = (cx.weak_entity(), cx.weak_entity());
        Page {
            hides: Some(Rc::new(move |text| {
                let header = header.unwrap_or_else(|| text.len() - front::split(text).1.len());
                std::iter::once(0..header).collect()
            })),
            names: Some(Rc::new(move |target| {
                let data = data.as_ref()?;
                let page = match &shown {
                    Some(shown) => led(data, shown, target),
                    None => data.corpus.resolve(target),
                };
                Some(data.corpus.pages[page?].title.clone())
            })),
            link: Some(Rc::new(move |written, cx| {
                let t = theme(cx);
                me.upgrade().map_or(t.dim, |me| me.read(cx).ink(written, t))
            })),
            under_title: Some(Rc::new(move |_, cx| {
                let under = under.upgrade().map(|me| me.read(cx).under_title(theme(cx)));
                under.unwrap_or_else(div).into_any_element()
            })),
            ..Page::default()
        }
    }

    /// The page's title and summary as they stand.
    fn named(&self) -> (String, String) {
        let read = || {
            let page = &self.data.as_ref()?.corpus.pages[self.page?];
            Some((page.title.clone(), page.summary.clone()))
        };
        self.live.clone().or_else(read).unwrap_or_default()
    }

    /// The summary and the line that close the page's head, under its
    /// title.
    fn under_title(&self, t: &Theme) -> Div {
        let k = self.k();
        let (_, summary) = self.named();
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
                            .text_color(alpha(crate::tokens::words(t, hue), 0.8))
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

/// What is said of a page beside its subject. A page may name no kind.
fn about(kind: &str, updated: Option<i32>, words: u32, today: i32) -> Vec<String> {
    let kind = Some(kind.to_owned()).filter(|kind| !kind.is_empty());
    let updated = updated.map(|day| format!("updated {}", age(day, today)));
    let minutes = (words as f32 / 220.).ceil().max(1.) as u32;
    let length = Some(format!("{minutes} min read"));
    [kind, updated, length].into_iter().flatten().collect()
}

impl Render for Reader {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let sheet = pane::scroll("reader")
            .size_full()
            .track_scroll(&self.scroll);
        let (Some(data), Some(p)) = (self.data.clone(), self.page) else {
            return sheet;
        };
        let page = &data.corpus.pages[p];
        let hue = data.hues[page.subject];
        let k = self.k();
        let subject = data.corpus.subjects[page.subject].name.clone();
        let about = about(&page.kind, page.updated, page.words, data.today);
        let look = self.look(&t);
        self.document.update(cx, |d, cx| d.set_look(look, cx));
        let is_read = matches!(self.read, Some(Ok(())));
        let (has_title, blocks) = {
            let d = self.document.read(cx);
            (is_read && d.has_title(), d.blocks().len())
        };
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
                            .text_color(crate::tokens::words(&t, hue))
                            .child(subject),
                    )
                    .children(about.iter().map(|m| div().child(format!("· {m}")))),
            )
            .when(!has_title, |d| {
                d.child(
                    div()
                        .text_size(px(r::TITLE * k))
                        .line_height(px(r::TITLE_LINE * k))
                        .font_family(t.ty.display)
                        .font_weight(t.ty.display_weight)
                        .text_color(t.text)
                        .child(self.named().0),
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
                .child(self.document.clone())
                .when(blocks <= usize::from(has_title), |d| {
                    d.child(div().text_color(t.dim).child("This page has no words yet."))
                })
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
            })
            .child(div().h(px(r::FOOT)));
        sheet
            .px(px(r::PAD_X))
            .pt(px(r::PAD_TOP))
            .font_family(t.ty.reading)
            .child(column)
    }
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
    fn a_page_says_nothing_in_place_of_what_it_lacks() {
        assert_eq!(about("", None, 9, 100), ["1 min read"]);
        assert_eq!(
            about("note", Some(100), 221, 100),
            ["note", "updated today", "2 min read"]
        );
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
    fn ages_read_as_a_person_says_them() {
        assert_eq!(age(100, 100), "today");
        assert_eq!(age(99, 100), "yesterday");
        assert_eq!(age(90, 100), "10 days ago");
        assert_eq!(age(0, 75), "2 months ago");
        assert_eq!(age(0, 800), "2 years ago");
    }
}
