//! The surface: what the agent published, as big as the room allows, and
//! where the user marks it. Pictures and clips sit on the dark ground
//! they read true on, one or two side by side (C) at the same zoom and
//! place; the wheel zooms about the pointer, a drag moves, a double click
//! goes between fit and 1:1, and a clip plays, scrubs and steps by the
//! frame. With a drawing tool a press marks instead: a pin, a box, an arrow
//! or a line, on a paused clip's frame. A page renders here (Windows) and a
//! click in Comment mode marks its element; the document is a paper he
//! grades (`sheet`).

use crate::app::{DeskApp, Drawing, Item, Pic, View, fit_scale};
use crate::desk::Pictures;
use crate::icons::Icon;
use crate::marks::{self, Tool};
use crate::menus::Target;
use crate::model::{Ask, Compare, Mark, MediaKind, Reply};
use crate::tokens::{self, CAP_TEXT, GAP, GAP_SMALL, META};
use crate::views::{button, icon_button};
use ahjo_app_kit::popup::{OpensPopup, Spot};
use ahjo_app_kit::theme::{FAMILY, Theme, alpha, rgb, theme};
use ahjo_app_kit::web_view::{self, WebViewSetup};
use ahjo_app_kit::widgets::kit::{self, GripEdge, Kind, Phase};
use ahjo_app_kit::widgets::pane;
use ahjo_app_kit::widgets::select;
use gpui::{
    AnyElement, App, BorderStyle, Bounds, ClickEvent, ContentMask, Context, Corners, Font,
    FontWeight, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, PathBuilder, Pixels,
    Point, RenderImage, ScrollDelta, ScrollEvent, SharedString, StyledImage, TextAlign, TextRun,
    Window, canvas, div, fill, font, img, point, prelude::*, px, quad, relative, transparent_black,
};
use std::sync::Arc;

/// What one panel of the surface draws.
enum Shown {
    Picture(Arc<RenderImage>, (f32, f32)),
    Waiting(String),
    Failed(String),
    /// What the app does not show itself: the browser does.
    Elsewhere(String),
}

/// The marks one panel draws: each with its number, whether it is the
/// selected one, and the one being drawn.
#[derive(Clone, Default)]
struct Ink {
    marks: Vec<(usize, Mark, bool)>,
    drawing: Option<Drawing>,
    /// The agent's replies here: the number his mark had, its spot, and
    /// whether it is dealt with (a hollow pin).
    replies: Vec<(usize, [f64; 2], bool)>,
    /// The reply pin held: the round before's picture, its round, and the
    /// spot it shows through around.
    lens: Option<(Arc<RenderImage>, u32, [f64; 2])>,
}

/// A picture as the last frame had it on the surface: what a press lands
/// on, and what a mark set there is stored with.
#[derive(Clone)]
pub struct Staged {
    pub item: Item,
    /// Its place among the ask's items.
    index: usize,
    /// The panel it is drawn in.
    slot: usize,
    /// Its own size, in its pixels.
    pub natural: (f32, f32),
    /// Compared, it is drawn over the one in front of the same panel.
    over: bool,
    /// His own picture stands here: `item` is the one it covers.
    pub his: bool,
    sf: f32,
}

/// The other picture drawn over the one in front, swiping or fading.
#[derive(Clone)]
struct Over {
    ink: Ink,
    image: Arc<RenderImage>,
    natural: (f32, f32),
    mode: Compare,
    split: f32,
    fade: f32,
}

/// What the agent said of `item`, and whether its option is the one
/// recommended (`rec`); none when there is neither.
pub(crate) fn caption(t: &Theme, item: &Item, rec: Option<usize>) -> Option<gpui::Div> {
    let words = [item.tag.as_str(), item.media.caption.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let is_rec = item.option.is_some() && item.option == rec;
    (!words.is_empty() || is_rec).then(|| {
        div()
            .debug_selector(|| "caption".into())
            .flex()
            .items_center()
            .gap(px(GAP_SMALL))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(tokens::RADIUS))
            .bg(alpha(t.bg, 0.78))
            .text_size(px(META))
            .text_color(t.text)
            .when(is_rec, |d| {
                d.child(
                    div()
                        .text_color(t.accent)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Recommended"),
                )
            })
            .child(div().truncate().child(words))
    })
}

impl DeskApp {
    /// The picture of his that is compared in the place of `media`.
    pub fn stand_in(&self, media: &str) -> Option<String> {
        self.draft().stand_ins.get(media).cloned()
    }

    /// Whether his own picture is seen now where `media` would be.
    pub(crate) fn is_covered(&self, media: &str) -> bool {
        let is_it = |s: &Staged| s.his && s.item.media.id == media;
        self.view.side && self.staged.iter().any(is_it)
    }

    /// Why his own picture takes no mark: the agent would be told of one on
    /// a picture it never showed.
    pub(crate) fn no_marks_on_his(&mut self, cx: &mut Context<Self>) {
        self.toast("Your own picture takes no marks. Write about it", cx);
    }

    /// `item` as it is compared: his picture in its place, named as his, or
    /// itself.
    fn compared_as(
        &mut self,
        ask: &Ask,
        desk: usize,
        item: &Item,
        playing: bool,
        cx: &mut Context<Self>,
    ) -> (Shown, Item, bool) {
        let his = self.stand_in(&item.media.id).filter(|_| self.view.side);
        let Some(id) = his else {
            return (
                self.shown(ask, desk, item, playing, cx),
                item.clone(),
                false,
            );
        };
        let shown = match self.pasted_picture(desk, &ask.id, &id, cx) {
            Some(Pic::Ready { image, w, h, .. }) => Shown::Picture(image.clone(), (*w, *h)),
            Some(Pic::Failed(e)) => Shown::Failed(e.clone()),
            _ => Shown::Waiting("Fetching your picture".into()),
        };
        (shown, self.named(item), true)
    }

    /// `item` as it is named where it is compared.
    fn named(&self, item: &Item) -> Item {
        let mut named = item.clone();
        if self.view.side && self.stand_in(&item.media.id).is_some() {
            named.option = None;
            named.tag = "Your picture".into();
            named.media.caption.clear();
        }
        named
    }

    fn shown(
        &mut self,
        ask: &Ask,
        desk: usize,
        item: &Item,
        playing: bool,
        cx: &mut Context<Self>,
    ) -> Shown {
        match item.media.kind() {
            MediaKind::Image => match self.picture(desk, ask, &item.media, cx) {
                Some(Pic::Ready { image, w, h, .. }) => Shown::Picture(image.clone(), (*w, *h)),
                Some(Pic::Failed(e)) => Shown::Failed(e.clone()),
                _ => Shown::Waiting("Fetching the picture".into()),
            },
            MediaKind::Video if playing => {
                let key = self.media_key(desk, ask, &item.media);
                if let Some(why) = self.clip_failed.get(&key) {
                    return Shown::Failed(format!("The clip does not play here: {why}"));
                }
                match self.player.as_mut() {
                    Some((k, p)) if *k == key => match (p.image(), &p.failed) {
                        (_, Some(e)) => Shown::Failed(e.clone()),
                        (Some(image), _) => {
                            Shown::Picture(image, (p.clip.width as f32, p.clip.height as f32))
                        }
                        (None, _) => Shown::Waiting("Decoding".into()),
                    },
                    _ => Shown::Waiting("Fetching the clip".into()),
                }
            }
            MediaKind::Video => Shown::Elsewhere("F shows this clip here".into()),
            MediaKind::OtherVideo => Shown::Elsewhere(format!(
                "{}: this kind of clip plays in the browser (O on the shown item)",
                item.media.file_name()
            )),
            MediaKind::Page | MediaKind::Text | MediaKind::Other => {
                Shown::Elsewhere(format!("{}: opens in the browser", item.media.file_name()))
            }
        }
    }

    /// The surface for the ask in front, filling what it is given.
    pub fn stage(
        &mut self,
        moment: Option<&crate::moving::Moment>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx).clone();
        let items = self.items();
        self.staged.clear();
        let Some(key) = self.current.clone() else {
            return div().size_full().bg(t.term_bg).into_any_element();
        };
        let Some(ask) = self.ask(&key).cloned() else {
            return div().size_full().bg(t.term_bg).into_any_element();
        };
        if items.is_empty() {
            return div().size_full().bg(t.term_bg).into_any_element();
        }
        let at = self.view.item.min(items.len() - 1);
        let shown_item = items[at].clone();
        let rec = if ask.questions.is_empty() {
            ask.recommended()
        } else {
            ask.questions
                .get(self.draft().at.unwrap_or(0))
                .and_then(|q| crate::model::recommended(&q.options, &q.recommend))
        };
        let grid = self.grid_showing();
        let (body, zoom, slots) = if grid {
            (
                self.all_surface(&t, &ask, key.0, &items, at, rec, window, cx),
                None,
                vec![at],
            )
        } else if shown_item.doc {
            (self.doc_surface(&t, cx), None, vec![at])
        } else if shown_item.kind() == Some(MediaKind::Page) {
            (self.page_surface(&t, &shown_item, cx), None, vec![at])
        } else if shown_item.kind() == Some(MediaKind::Text) {
            let sheet = self.written_surface(&t, &ask, key.0, &shown_item, rec, cx);
            (sheet, None, vec![at])
        } else {
            self.pictures_surface(&t, &ask, key.0, &items, at, rec, window, cx)
        };
        let body = self.arriving(moment, body);
        let film = (!grid)
            .then(|| self.film(&t, &ask, key.0, &items, &slots, rec, cx))
            .flatten()
            .map(|film| self.arriving(moment, film));
        let video = shown_item.kind() == Some(MediaKind::Video);
        // A page's marks stand inside the page, where nothing of the
        // app's can be drawn over it: its note is written under it. A
        // picture's is written beside the mark (`pictures_surface`).
        let page_note = (shown_item.kind() == Some(MediaKind::Page))
            .then(|| self.note_card(&t, &shown_item, cx))
            .flatten();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.term_bg)
            .child(self.tools(&t, &shown_item, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .child(body)
                    .children(zoom.map(|z| {
                        div()
                            .absolute()
                            .right(px(GAP))
                            .bottom(px(GAP))
                            .rounded(px(tokens::RADIUS))
                            .bg(alpha(t.bg, 0.85))
                            .child(
                                button(&t, "zoom", z, Kind::Quiet)
                                    .tooltip(kit::tip(
                                        "Click to fit · wheel zooms at the pointer · drag or the middle button moves · Z fits · 0 is 1:1",
                                    ))
                                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                                        app.view.fit = true;
                                        app.view.scale = 1.;
                                        app.view.pan = (0., 0.);
                                        cx.notify();
                                    })),
                            )
                    })),
            )
            .children(page_note.map(|card| {
                div()
                    .flex_none()
                    .flex()
                    .justify_center()
                    .p(px(GAP_SMALL))
                    .child(card)
            }))
            .when(video, |d| d.child(self.transport(&t, &shown_item, cx)))
            .children(film)
            .into_any_element()
    }

    /// Every picture of the ask in one view (AH88), each as large as the
    /// room lets all of them be, with its caption under it; the lit one is
    /// the one in front, the arrows move it, and a click or Enter opens
    /// one. Many scroll by rows, and the lit row stays in view.
    #[allow(clippy::too_many_arguments)]
    fn all_surface(
        &mut self,
        t: &Theme,
        ask: &Ask,
        desk: usize,
        items: &[Item],
        at: usize,
        rec: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let room = match self.grid_at.get() {
            Some(b) if b.size.width > px(0.) => (f32::from(b.size.width), f32::from(b.size.height)),
            _ => {
                let (w, h) = self.stage_room(window);
                (w, h + tokens::STRIP_H)
            }
        };
        let inner = (room.0 - 2. * GAP, room.1 - 2. * GAP);
        let shape = self.last_shape.get();
        let (cols, width) =
            tokens::all_in_view(items.len(), inner, shape, GAP, tokens::ALL_CAPTION);
        self.grid_cols.set(cols);
        let rows_n = items.len().div_ceil(cols);
        let fits = (width / shape.max(0.1) + tokens::ALL_CAPTION) * rows_n as f32
            + GAP * (rows_n.saturating_sub(1)) as f32
            <= inner.1;
        let tall = width / shape.max(0.1);
        let marked: Vec<String> = self.marks().into_iter().filter_map(|m| m.media).collect();
        let mut tiles = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let pic = match item.kind() {
                Some(MediaKind::Image) => match self.picture(desk, ask, &item.media, cx) {
                    Some(Pic::Ready { image, .. }) => Some(image.clone()),
                    _ => None,
                },
                _ => None,
            };
            let word = match item.kind() {
                None | Some(MediaKind::Text) => "Document",
                Some(MediaKind::Video | MediaKind::OtherVideo) => "Clip",
                Some(MediaKind::Page) => "Page",
                _ => "",
            };
            let on = i == at;
            let is_rec = item.option.is_some() && item.option == rec;
            let has_marks = marked.contains(&item.media.id);
            let caption: SharedString = match item.media.caption.as_str() {
                "" => item.media.file_name().to_string().into(),
                c => c.to_string().into(),
            };
            tiles.push(
                div()
                    .id(SharedString::from(format!("all-{}", item.media.id)))
                    .debug_selector(move || format!("all-{i}"))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .rounded(px(tokens::RADIUS))
                    .border_2()
                    .border_color(if on { t.accent } else { t.divider })
                    .bg(t.surface)
                    .hover(|d| d.bg(t.raised))
                    .cursor_pointer()
                    .overflow_hidden()
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(tall))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(t.text2)
                            .children(
                                pic.map(|image| {
                                    img(image).size_full().object_fit(ObjectFit::Contain)
                                }),
                            )
                            .when(!word.is_empty(), |d| d.child(word))
                            .when(has_marks, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .right(px(GAP_SMALL))
                                        .top(px(GAP_SMALL))
                                        .size(px(tokens::PIN))
                                        .rounded_full()
                                        .bg(rgb(tokens::MARK_INK)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .h(px(tokens::ALL_CAPTION))
                            .flex_none()
                            .px(px(GAP_SMALL))
                            .flex()
                            .items_center()
                            .gap(px(GAP_SMALL))
                            .text_size(px(CAP_TEXT))
                            .when(!item.tag.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .px(px(4.))
                                        .rounded(px(ahjo_app_kit::theme::size::RADIUS_TAG))
                                        .bg(if is_rec { t.accent } else { t.raised })
                                        .text_color(if is_rec { t.on_accent() } else { t.text })
                                        .font_weight(FontWeight::BOLD)
                                        .child(item.tag.clone()),
                                )
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(if on { t.text } else { t.text2 })
                                    .child(caption.clone()),
                            ),
                    )
                    .tooltip(kit::tip(caption))
                    .on_popup(MouseButton::Right, DeskApp::on_right(Target::Item(i), cx))
                    .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.open_item(i, cx))),
            );
        }
        let mut rows = Vec::new();
        let mut tiles = tiles.into_iter().peekable();
        while tiles.peek().is_some() {
            let row: Vec<gpui::Stateful<gpui::Div>> = tiles.by_ref().take(cols).collect();
            let empty = cols - row.len();
            rows.push(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(GAP))
                    .children(row)
                    .children((0..empty).map(|_| div().flex_1().min_w_0())),
            );
        }
        let grid_at = self.grid_at.clone();
        div()
            .id("all")
            .debug_selector(|| "all".into())
            .relative()
            .size_full()
            .bg(t.term_bg)
            .child(
                canvas(move |b, _, _| grid_at.set(Some(b)), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .child(
                pane::scroll("all-rows")
                    .track_scroll(&self.grid_scroll)
                    .size_full()
                    .p(px(GAP))
                    .gap(px(GAP))
                    .when(fits, |d| d.justify_center())
                    .children(rows),
            )
            .into_any_element()
    }

    /// The tools over the surface, as icons whose tooltips say their name
    /// and key: how a press marks, and Note, a word on the whole of what
    /// is shown. At the right, the surface alone in the window, or back.
    fn tools(&mut self, t: &Theme, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        // The tools give way in a narrow surface; the corner button stays.
        let bar = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap(px(2.))
            .overflow_hidden();
        let row = div()
            .h(px(tokens::TOOLS))
            .flex_none()
            .px(px(GAP_SMALL))
            .flex()
            .items_center()
            .gap(px(2.))
            .bg(t.surface)
            .border_b_1()
            .border_color(t.divider)
            .text_size(px(META))
            .text_color(t.text2);
        let full = icon_button(
            t,
            "full",
            if self.full {
                Icon::Shrink
            } else {
                Icon::Expand
            },
            false,
        )
        .tooltip(kit::tip(if self.full {
            "Back beside the answer · F11 or Esc"
        } else {
            "The picture alone, full window · F11"
        }))
        .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.toggle_full(cx)));
        // Alone in the window, the ask says what it is at the top.
        let name = self.full.then(|| {
            let ask = self.current_ask();
            let words = ask
                .map(|a| format!("{} · {}", a.id, a.title))
                .unwrap_or_default();
            div()
                .flex_1()
                .min_w_0()
                .px(px(GAP))
                .truncate()
                .text_color(t.text2)
                .child(select::label("full-name", words))
        });
        // One picture with the strip, or all of them in one view: switched
        // here, where the pictures are, and kept (AH88).
        let now = self.config.pictures;
        let switch = (self.items().len() > 1).then(|| {
            let choice = |key: &'static str, word: &'static str, tip: &'static str, to: Pictures| {
                kit::option(t, SharedString::from(key), word, now == to)
                    .debug_selector(move || key.into())
                    .text_size(px(META))
                    .tooltip(kit::tip(tip))
                    .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.set_pictures(to, cx)))
            };
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(2.))
                .mr(px(GAP_SMALL))
                .child(choice(
                    "pictures-one",
                    "One",
                    "One picture at a time, the rest on the strip under it",
                    Pictures::One,
                ))
                .child(choice(
                    "pictures-all",
                    "All",
                    "Every picture in one view · the arrows move · Enter or a click opens one · Esc goes back",
                    Pictures::All,
                ))
        });
        let tail = |bar: gpui::Div| row.child(bar.children(name)).children(switch).child(full);
        if item.doc {
            return tail(
                bar.child(
                    div()
                        .px(px(GAP_SMALL))
                        .min_w_0()
                        .truncate()
                        .child(select::words(item.media.path.clone())),
                ),
            )
            .into_any_element();
        }
        let read_only = self.read_only();
        if item.kind() == Some(MediaKind::Page) {
            let comment = self.page_comment;
            let inside = web_view::SHOWS_INSIDE;
            let bar = bar
                .when(inside && !read_only, |d| {
                    d.child(
                        icon_button(t, "browse", Icon::Look, !comment)
                            .tooltip(kit::tip("Browse · V: the page works as in a browser"))
                            .on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                                app.set_tool(Tool::Look, cx)
                            })),
                    )
                    .child(
                        icon_button(t, "comment", Icon::Pin, comment)
                            .tooltip(kit::tip("Comment · P: click an element to mark it"))
                            .on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                                app.set_tool(Tool::Pin, cx)
                            })),
                    )
                    .child(self.note_button(t, cx))
                })
                .child(div().w(px(GAP_SMALL)))
                .child(
                    button(t, "open-page", "Open in browser", Kind::Quiet)
                        .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.open_media(cx))),
                );
            return tail(bar).into_any_element();
        }
        if item.kind() == Some(MediaKind::Text) {
            let bar = bar
                .child(
                    div()
                        .px(px(GAP_SMALL))
                        .min_w_0()
                        .truncate()
                        .child(select::words(item.media.file_name().to_string())),
                )
                .child(
                    button(t, "open-text", "Open in browser", Kind::Quiet)
                        .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.open_media(cx))),
                );
            return tail(bar).into_any_element();
        }
        let markable = matches!(item.kind(), Some(MediaKind::Image | MediaKind::Video));
        if read_only {
            let n = self.marks().len();
            return tail(bar.child(div().px(px(GAP_SMALL)).child(match n {
                0 => "Answered · sent without marks".to_string(),
                1 => "Answered · your mark as you sent it".to_string(),
                n => format!("Answered · your {n} marks as you sent them"),
            })))
            .into_any_element();
        }
        if !markable {
            return tail(
                bar.child(
                    div()
                        .px(px(GAP_SMALL))
                        .child(item.media.file_name().to_string()),
                ),
            )
            .into_any_element();
        }
        let mut bar = bar;
        for tool in [Tool::Look].into_iter().chain(Tool::DRAW) {
            bar = bar.child(
                icon_button(
                    t,
                    SharedString::from(format!("tool-{}", tool.name())),
                    tool_icon(tool),
                    self.tool == tool,
                )
                .tooltip(kit::tip(format!("{} · {}", tool.name(), tool.key())))
                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.set_tool(tool, cx))),
            );
        }
        tail(
            bar.child(div().mx(px(GAP_SMALL)).w(px(1.)).h(px(18.)).bg(t.divider))
                .child(self.note_button(t, cx)),
        )
        .into_any_element()
    }

    /// Note: a word on the whole of what is shown, not on a point of it.
    fn note_button(&self, t: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let item = self.facing_item(None);
        let at = (item.as_ref()).and_then(|i| self.clip_of(&i.media.id).map(|a| a.1));
        let on = self.selected.as_ref().is_some_and(|id| {
            self.marks().iter().any(|m| {
                &m.id == id
                    && marks::is_whole(m)
                    && item
                        .as_ref()
                        .is_some_and(|i| m.media.as_deref() == Some(i.media.id.as_str()))
                    && (m.frame.is_none() || m.frame == at)
            })
        });
        icon_button(t, "tool-note", Icon::Note, on)
            .tooltip(kit::tip("Note on the whole of it · N"))
            .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.note(cx)))
    }

    /// The selected mark's words in a card of their own: its number, what
    /// it is, Remove and Done, and the field. The caller stands it beside
    /// the mark.
    fn note_card(&mut self, t: &Theme, item: &Item, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.read_only() {
            return None;
        }
        let id = self.selected.clone()?;
        let (n, m) = self.numbered().into_iter().find(|(_, m)| m.id == id)?;
        if m.media.as_deref() != Some(item.media.id.as_str()) {
            return None;
        }
        let ink = rgb(tokens::ink(m.color.as_deref()));
        let gone = m.id.clone();
        let field = self.mark_note.clone();
        Some(
            div()
                .child(
                    div()
                        .id("note-card")
                        .debug_selector(|| "note-card".into())
                        .occlude()
                        .w(px(tokens::NOTE_CARD))
                        .flex()
                        .flex_col()
                        .gap(px(GAP_SMALL))
                        .p(px(GAP))
                        .rounded(px(tokens::RADIUS + 2.))
                        .border_1()
                        .border_color(t.divider)
                        .bg(alpha(t.surface, 0.97))
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(GAP_SMALL))
                                .text_size(px(META))
                                .text_color(t.text2)
                                .child(
                                    div()
                                        .size(px(tokens::BADGE))
                                        .flex_none()
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .bg(ink)
                                        .text_color(t.term_bg)
                                        .text_size(px(tokens::BADGE_TEXT))
                                        .font_weight(FontWeight::BOLD)
                                        .child(n.to_string()),
                                )
                                .child(marks::what(&m, None))
                                .child(div().flex_1())
                                .child(button(t, "note-remove", "Remove", Kind::Quiet).on_click(
                                    cx.listener(move |app, _: &ClickEvent, _, cx| {
                                        app.delete_mark(&gone, cx)
                                    }),
                                ))
                                // His words are the mark's as he types:
                                // closing keeps them.
                                .child(kit::close(t, "note-close", Some("Enter")).on_click(
                                    cx.listener(|app, _: &ClickEvent, _, cx| {
                                        app.select_mark(None, false, cx);
                                        app.aim(crate::app::Aim::Surface, cx);
                                    }),
                                )),
                        )
                        .child(
                            div()
                                .px(px(8.))
                                .py(px(6.))
                                .bg(t.bg)
                                .border_1()
                                .border_color(t.divider)
                                .rounded(px(tokens::RADIUS))
                                .debug_selector(|| "note-field".into())
                                .child(field),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Where the selected mark's number stands on its picture, in the
    /// window, as `paint_ink` draws it: what its card stands beside.
    /// Worked out from the room the picture had last frame and the view
    /// now, so the card keeps to its mark as the picture moves.
    fn selected_badge(&self) -> Option<(Item, Bounds<Pixels>)> {
        let id = self.selected.as_ref()?;
        let m = self.marks().into_iter().find(|m| &m.id == id)?;
        let is_its = |s: &&Staged| !s.his && Some(&s.item.media.id) == m.media.as_ref();
        let on = self.staged.iter().find(is_its)?;
        let room = self.room_of(on)?;
        let to = self.drawn(on)?;
        let size = gpui::size(px(tokens::BADGE), px(tokens::BADGE));
        if marks::is_whole(&m) {
            let split = self.swiped().then_some(self.view.split);
            let inside = to.intersect(&whole_room(seen(room, split, on.over), on.over));
            let x = inside.right() - px(GAP + tokens::BADGE + tokens::PIN);
            let y = inside.origin.y + px(GAP);
            return Some((on.item.clone(), Bounds::new(point(x, y), size)));
        }
        let p = m.points.first()?;
        let at = point(
            to.origin.x + to.size.width * p[0] as f32,
            to.origin.y + to.size.height * p[1] as f32,
        );
        // Kept inside the room: a mark zoomed out of sight keeps its card
        // at the room's edge.
        let x = (at.x + px(tokens::PIN)).clamp(room.origin.x, room.right() - size.width);
        let y = (at.y - px(tokens::BADGE + tokens::PIN / 2.))
            .clamp(room.origin.y, room.bottom() - size.height);
        Some((on.item.clone(), Bounds::new(point(x, y), size)))
    }

    /// Whether the picture in front has been drawn, and so can be marked.
    pub fn picture_shown(&self) -> bool {
        self.drawn_at.borrow().first().is_some_and(Option::is_some)
    }

    /// How many pictures the surface shows, so that each can be marked.
    pub fn compared(&self) -> usize {
        self.staged.len()
    }

    /// Two pictures share a panel, one each side of the line.
    fn swiped(&self) -> bool {
        self.staged.iter().any(|s| s.over) && self.compare_mode() == Compare::Swipe
    }

    /// The room of the panel `on` is drawn in.
    fn room_of(&self, on: &Staged) -> Option<Bounds<Pixels>> {
        self.rooms.borrow().get(on.slot).copied()
    }

    /// Where `on` is drawn, in the window.
    fn drawn(&self, on: &Staged) -> Option<Bounds<Pixels>> {
        // Before its first frame there is nothing to press.
        (*self.drawn_at.borrow().get(on.slot)?)?;
        Some(placed(self.room_of(on)?, on.natural, self.view, on.sf))
    }

    /// The picture that takes a mark at `p`, the one seen there: swiping,
    /// the one on that side of the line; fading, the one that shows more;
    /// side by side, the one in that panel. Without a spot, or between two
    /// panels, the one in front, or the one a fade shows more.
    pub fn facing(&self, p: Option<Point<Pixels>>) -> Option<&Staged> {
        let front = self.staged.first()?;
        if let Some(other) = self.staged.iter().find(|s| s.over) {
            let on_other = match (self.compare_mode(), p) {
                (Compare::Swipe, Some(p)) => self
                    .room_of(front)
                    .is_some_and(|b| p.x >= b.origin.x + b.size.width * self.view.split),
                (Compare::Fade, _) => self.view.fade > 0.5,
                _ => false,
            };
            return Some(if on_other { other } else { front });
        }
        let within = |s: &&Staged| {
            p.zip(self.room_of(s))
                .is_some_and(|(p, room)| room.contains(&p))
        };
        self.staged.iter().find(within).or(Some(front))
    }

    /// What `facing` finds, or the item in front when no picture is drawn.
    pub fn facing_item(&self, p: Option<Point<Pixels>>) -> Option<Item> {
        let front = self.shown_item()?;
        // Another came in front since the last frame.
        let current = |s: &Staged| s.item.media.id == front.media.id;
        match self.facing(p) {
            Some(on) if self.staged.first().is_some_and(current) => Some(on.item.clone()),
            _ => Some(front),
        }
    }

    /// Brings the compared picture at `index` of the ask's items in sight
    /// where `mark` is, moving the line or the fade; false when it is not
    /// among those compared.
    pub(crate) fn uncover(&mut self, index: usize, mark: &Mark) -> bool {
        let is_it = |s: &&Staged| {
            s.index == index && s.item.media.id.as_str() == mark.media.as_deref().unwrap_or("")
        };
        let Some(on) = self.staged.iter().find(is_it).filter(|_| self.view.side) else {
            return false;
        };
        if on.his {
            // Only alone does the picture it covers show.
            self.view.side = false;
            self.staged.clear();
            return false;
        }
        if !self.staged.iter().any(|s| s.over) {
            return true;
        }
        let over = on.over;
        if self.compare_mode() == Compare::Fade {
            if (self.view.fade > 0.5) != over {
                self.view.fade = if over { 1. } else { 0. };
            }
            return true;
        }
        let split = self.view.split;
        let spot = mark.points.first().filter(|_| !marks::is_whole(mark));
        self.view.split = match (spot, self.room_of(on), self.drawn(on)) {
            (Some(p), Some(room), Some(to)) => {
                let x = to.origin.x + to.size.width * p[0] as f32;
                let x = f32::from(x - room.origin.x) / f32::from(room.size.width).max(1.);
                match over {
                    true if x < split => (x - tokens::UNCOVER).max(0.),
                    false if x >= split => (x + tokens::UNCOVER).min(1.),
                    _ => split,
                }
            }
            // Of a note on the whole, enough of the picture to hold it.
            _ if over => split.min(1. - tokens::UNCOVER),
            _ => split.max(tokens::UNCOVER),
        };
        true
    }

    /// The mark under `p` in the window, of the picture seen there: near a
    /// pin, a line or a box's edge, or with `inside` anywhere in a box.
    fn mark_under(&self, p: Point<Pixels>, inside: bool) -> Option<String> {
        let on = self.facing(Some(p)).filter(|on| !on.his)?;
        let b = self.drawn(on)?;
        let item = &on.item;
        let (w, h) = (
            f32::from(b.size.width).max(1.),
            f32::from(b.size.height).max(1.),
        );
        let at = [
            f64::from(f32::from(p.x - b.origin.x) / w),
            f64::from(f32::from(p.y - b.origin.y) / h),
        ];
        let frame = self
            .clip_of(&item.media.id)
            .map(|(_, frame)| frame as usize);
        let shown: Vec<Mark> = self
            .marks()
            .into_iter()
            .filter(|m| marks::shows_on(m, &item.media.id, frame))
            .collect();
        marks::under(
            &shown,
            at,
            (f64::from(w), f64::from(h)),
            f64::from(tokens::MARK_REACH),
            inside,
        )
        .map(|m| m.id.clone())
    }

    /// The room the pictures had last frame (all their panels together),
    /// or, before any, the window's middle.
    fn stage_room(&self, window: &Window) -> (f32, f32) {
        let rooms = self.rooms.borrow();
        match rooms.iter().copied().reduce(|a, b| a.union(&b)) {
            Some(b) if b.size.width > px(0.) => (f32::from(b.size.width), f32::from(b.size.height)),
            _ => {
                let v = window.viewport_size();
                let (w, h) = (f32::from(v.width), f32::from(v.height));
                let (list, talk) = if self.full { (0., 0.) } else { self.columns(w) };
                (w - list - talk, h - tokens::TOOLS - tokens::STRIP_H)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn pictures_surface(
        &mut self,
        t: &Theme,
        ask: &Ask,
        desk: usize,
        items: &[Item],
        at: usize,
        rec: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<String>, Vec<usize>) {
        let mut slots = vec![at];
        let mut cols = 1;
        let mode = self.compare_mode();
        // Swiping or fading, the other picture is drawn over the one in
        // front, in one panel.
        let over_at = self
            .partner(items, Item::compares)
            .filter(|_| self.view.side && mode != Compare::Side)
            .filter(|&p| p != at);
        if self.view.side && mode == Compare::Side {
            // Every picture of the ask at once, in the rows and columns
            // that draw them largest, while each still reads; past that,
            // the one in front and its partner, the strip for the rest.
            let pictures: Vec<usize> = (0..items.len())
                .filter(|&j| j != at && items[j].compares())
                .collect();
            let room = self.stage_room(window);
            let shape = self.last_shape.get();
            let (c, least) = tokens::grid(pictures.len() + 1, room, shape, 2.);
            if pictures.len() > 1 && least >= tokens::SIDE_LEAST {
                slots.extend(pictures);
                cols = c;
            } else if let Some(p) = self.partner(items, Item::compares) {
                slots.push(p);
                cols = tokens::grid(2, room, shape, 2.).0;
            }
        }
        self.rooms
            .borrow_mut()
            .resize(slots.len(), Bounds::default());
        self.rooms.borrow_mut().truncate(slots.len());
        self.drawn_at.borrow_mut().resize(slots.len(), None);
        self.drawn_at.borrow_mut().truncate(slots.len());
        let sf = window.scale_factor();
        let other = over_at.map(|p| self.compared_as(ask, desk, &items[p], false, cx));
        let over_his = other.as_ref().is_some_and(|(.., his)| *his);
        let names = over_at.map(|p| {
            let named = |i: usize| self.named(&items[i]);
            (named(at), named(p))
        });
        let over = other.and_then(|(shown, ..)| match shown {
            Shown::Picture(image, natural) => Some(Over {
                ink: Ink::default(),
                image,
                natural,
                mode,
                split: self.view.split,
                fade: self.view.fade,
            }),
            _ => None,
        });
        let over_controls = names
            .zip(over.as_ref())
            .map(|((front, other), o)| self.over_controls(t, o, &front, &other, window, cx))
            .unwrap_or_default();
        let mut over_controls = Some(over_controls);
        let fading = over.is_some() && mode == Compare::Fade;
        let mut panels = Vec::new();
        let mut natural = None;
        for (slot, &i) in slots.iter().enumerate() {
            let item = &items[i];
            let (shown, named, his) = self.compared_as(ask, desk, item, slot == 0, cx);
            if slot == 0
                && let Shown::Picture(_, n) = &shown
            {
                natural = Some(*n);
                self.last_shape.set(n.0 / n.1.max(1.));
            }
            let staged = |index: usize, natural, over, his| Staged {
                item: items[index].clone(),
                index,
                slot,
                natural,
                over,
                his,
                sf,
            };
            if let Shown::Picture(_, n) = &shown {
                self.staged.push(staged(i, *n, false, his));
            }
            let mut ink = match his {
                true => Ink::default(),
                false => self.ink(ask, desk, item, cx),
            };
            let (mut over, controls) = if slot == 0 {
                (over.clone(), over_controls.take().unwrap_or_default())
            } else {
                (None, vec![])
            };
            if let Some((o, p)) = over.as_mut().zip(over_at)
                && matches!(shown, Shown::Picture(..))
            {
                self.staged.push(staged(p, o.natural, true, over_his));
                if !over_his {
                    o.ink = self.ink(ask, desk, &items[p], cx);
                }
                if fading {
                    // Two pictures' marks at once would not say whose each
                    // is: those of the one that shows more.
                    let hidden = if o.fade > 0.5 { &mut ink } else { &mut o.ink };
                    hidden.marks.retain(|(_, _, selected)| *selected);
                    hidden.replies.clear();
                }
            }
            let places = match over_at.filter(|_| slot == 0) {
                Some(p) => vec![item.media.id.clone(), items[p].media.id.clone()],
                None if slots.len() > 1 => vec![item.media.id.clone()],
                None => vec![],
            };
            let split = (mode == Compare::Swipe).then_some(self.view.split);
            let places = drop_places(t, places, split.unwrap_or(0.5), cx);
            panels.push((
                i,
                self.panel(
                    t,
                    slot,
                    &named,
                    shown,
                    rec,
                    slots.len() > 1,
                    ink,
                    over,
                    controls,
                    places,
                    cx.weak_entity(),
                ),
            ));
        }
        // Laid out in the ask's order, so a picture keeps its place as the
        // one in front changes.
        panels.sort_by_key(|(i, _)| *i);
        let mut rows = Vec::new();
        let mut panels = panels.into_iter().map(|(_, p)| p).peekable();
        while panels.peek().is_some() {
            let row: Vec<AnyElement> = panels.by_ref().take(cols).collect();
            // A short last row keeps its cells the others' size.
            let empty = cols - row.len();
            rows.push(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(2.))
                    .children(row)
                    .children((0..empty).map(|_| div().flex_1().min_w_0())),
            );
        }
        let shown_natural = natural;
        let natural = natural.unwrap_or((1., 1.));
        // Fitted, the picture says its own size; zoomed, the size is
        // worth a word, and a click on it fits again.
        let zoom = shown_natural
            .filter(|_| !self.view.fit)
            .map(|n| format!("{}%", (self.scale_now(n, window) * 100.).round()));
        let drawing = self.tool != Tool::Look && shown_natural.is_some();
        // The selected mark's note, written in place beside it: on the
        // surface, following the mark as the picture moves.
        let card =
            (self.selected_badge().zip(self.stage_at.get())).and_then(|((item, spot), room)| {
                let card = self.note_card(t, &item, cx)?;
                let at = beside_in(room, spot, (tokens::NOTE_CARD, tokens::NOTE_CARD_H));
                Some(div().absolute().left(at.x).top(at.y).child(card))
            });
        // The agent's replies at his pins, while looking in one panel.
        let replies = match self.stage_at.get() {
            Some(room) if slots.len() == 1 && self.tool == Tool::Look => {
                self.reply_cards(t, ask, room)
            }
            _ => vec![],
        };
        let stage_at = self.stage_at.clone();
        let stage = div()
            .id("stage")
            .debug_selector(|| "stage".into())
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(2.))
            .bg(t.term_bg)
            .map(|d| {
                if drawing {
                    d.cursor_crosshair()
                } else if self.held.is_some() {
                    d.cursor_grabbing()
                } else {
                    d.cursor_grab()
                }
            })
            .child(
                canvas(move |b, _, _| stage_at.set(Some(b)), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .children(rows)
            // The wheel here zooms the pictures, Ctrl or not; the app's zoom
            // leaves it to them.
            .child(ahjo_app_kit::zoom::claim(|_, _| true))
            .on_scroll(cx.listener(move |app, e: &ScrollEvent, window, cx| {
                // A wheel's notch is one step however many lines it says;
                // a touchpad's pixels zoom smoothly.
                let dy = match e.delta {
                    ScrollDelta::Lines(p) => p.y.signum() * p.y.abs().min(1.),
                    ScrollDelta::Pixels(p) => f32::from(p.y) / 40.,
                };
                if dy.abs() < f32::EPSILON {
                    return;
                }
                app.zoom_at(
                    tokens::ZOOM_STEP.powf(dy.clamp(-1., 1.)),
                    Some(e.position),
                    natural,
                    window,
                );
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |app, e: &MouseDownEvent, window, cx| {
                    window.focus(&app.focus, cx);
                    // A reply pin held shows the round before around it.
                    if !drawing && let Some(id) = app.reply_under(e.position) {
                        app.lens = Some(id);
                        cx.notify();
                        return;
                    }
                    if drawing {
                        match app.on_picture(e.position) {
                            Some((item, n)) => app.draw_start(&item.media.id, n, cx),
                            None if app.facing(Some(e.position)).is_some_and(|on| on.his) => {
                                app.no_marks_on_his(cx)
                            }
                            None => {}
                        }
                        return;
                    }
                    // A click on a mark opens its note beside it; one
                    // anywhere else puts the open note away.
                    if e.click_count == 1 {
                        match app.mark_under(e.position, false) {
                            Some(id) => return app.open_mark(&id, cx),
                            None if app.selected.is_some() => app.select_mark(None, false, cx),
                            None => {}
                        }
                    }
                    if kit::second_press(e) {
                        if app.view.fit {
                            let s = app.scale_now(natural, window);
                            app.zoom_at(1. / s, Some(e.position), natural, window);
                        } else {
                            app.view.fit = true;
                            app.view.pan = (0., 0.);
                        }
                        cx.notify();
                        return;
                    }
                    app.held = Some((e.position, app.view.pan));
                }),
            )
            // A right click: what can be done here, on the mark under it
            // and at the spot.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |app, e: &MouseDownEvent, window, cx| {
                    window.focus(&app.focus, cx);
                    app.drawing = None;
                    let his = app.facing(Some(e.position)).filter(|on| on.his);
                    let target = match his {
                        Some(on) => Target::StandIn(on.item.media.id.clone()),
                        None => Target::Surface {
                            item: app.facing_item(Some(e.position)),
                            at: app.on_picture(e.position).map(|(_, at)| at),
                            mark: app.mark_under(e.position, true),
                        },
                    };
                    app.context_menu(target, Spot::point(e.position), cx);
                }),
            )
            // The middle button moves the picture whatever the tool.
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |app, e: &MouseDownEvent, _, _| {
                    app.held = Some((e.position, app.view.pan));
                }),
            )
            .on_mouse_move(cx.listener(move |app, e: &MouseMoveEvent, window, cx| {
                if app.lens.is_some() && e.pressed_button != Some(MouseButton::Left) {
                    app.lens = None;
                    cx.notify();
                }
                if app.drawing.is_some() {
                    if e.pressed_button != Some(MouseButton::Left) {
                        return app.draw_end(cx);
                    }
                    if let Some(n) = app.drawing_at(e.position) {
                        app.draw_move(n, cx);
                    }
                    return;
                }
                let Some((from, pan)) = app.held else { return };
                if e.pressed_button.is_none() {
                    app.held = None;
                    cx.notify();
                    return;
                }
                if app.view.fit {
                    // A drag from fit moves the picture at the size it is;
                    // a click alone leaves it fitted to its room.
                    app.view.scale = app.scale_now(natural, window);
                    app.view.fit = false;
                }
                let want = (
                    pan.0 + f32::from(e.position.x - from.x),
                    pan.1 + f32::from(e.position.y - from.y),
                );
                app.view.pan = app.kept_in_view(want);
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|app, _, _, cx| {
                    if app.lens.take().is_some() {
                        cx.notify();
                        return;
                    }
                    if app.drawing.is_some() {
                        return app.draw_end(cx);
                    }
                    app.held = None;
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|app, _, _, cx| {
                    app.held = None;
                    cx.notify();
                }),
            )
            .children(replies)
            .children(card);
        if let Some(p) = over_at {
            slots.push(p);
        }
        (stage.into_any_element(), zoom, slots)
    }

    /// The marks and replies drawn on `item`, and what is drawn on it now.
    fn ink(&mut self, ask: &Ask, desk: usize, item: &Item, cx: &mut Context<Self>) -> Ink {
        let media = &item.media.id;
        let frame = self.clip_of(media).map(|(_, frame)| frame as usize);
        Ink {
            marks: self
                .numbered()
                .into_iter()
                .filter(|(_, m)| marks::shows_on(m, media, frame))
                .map(|(n, m)| {
                    let selected = self.selected.as_deref() == Some(&m.id);
                    (n, m, selected)
                })
                .collect(),
            drawing: self.drawing.clone().filter(|d| &d.media == media),
            replies: self
                .replies_on(media)
                .iter()
                .map(|(n, r)| (*n, r.was.points[0], r.done))
                .collect(),
            lens: self.lens_picture(ask, desk, item, cx),
        }
    }

    /// The round before's picture under the held reply pin on `item`, its
    /// round, and the spot: what the lens shows.
    fn lens_picture(
        &mut self,
        ask: &Ask,
        desk: usize,
        item: &Item,
        cx: &mut Context<Self>,
    ) -> Option<(Arc<RenderImage>, u32, [f64; 2])> {
        let id = self.lens.clone()?;
        let reply = ask
            .replies
            .iter()
            .find(|r| r.mark == id && r.media.as_deref() == Some(item.media.id.as_str()))?;
        let spot = *reply.was.points.first()?;
        let before = ask.history.last()?.clone();
        let media = before
            .all_media()
            .into_iter()
            .find(|m| Some(&m.id) == reply.was.media.as_ref())?
            .clone();
        match self.picture(desk, &before, &media, cx)? {
            Pic::Ready { image, .. } => Some((image.clone(), before.round(), spot)),
            _ => None,
        }
    }

    /// The reply pin under `p` in the window, on the picture seen there.
    fn reply_under(&self, p: Point<Pixels>) -> Option<String> {
        let on = self.facing(Some(p)).filter(|on| !on.his)?;
        let b = self.drawn(on)?;
        let reach = tokens::BADGE / 2. + tokens::MARK_REACH / 2.;
        self.replies_on(&on.item.media.id)
            .into_iter()
            .find(|(_, r)| {
                let q = r.was.points[0];
                let x = b.origin.x + b.size.width * q[0] as f32;
                let y = b.origin.y + b.size.height * q[1] as f32;
                f32::from(p.x - x).hypot(f32::from(p.y - y)) <= reach
            })
            .map(|(_, r)| r.mark)
    }

    /// The agent's replies on the picture in front, and on the one compared
    /// with it, each in a card beside his pin: what he said in the round
    /// before, what the agent did. A pin the other picture hides has none.
    fn reply_cards(&self, t: &Theme, ask: &Ask, stage: Bounds<Pixels>) -> Vec<AnyElement> {
        let round = ask.round();
        let mut taken: Vec<Bounds<Pixels>> = Vec::new();
        let compared = self.staged.len() > 1;
        let mut cards = Vec::new();
        for on in self.staged.iter().filter(|on| !on.his) {
            let Some(to) = self.drawn(on) else { continue };
            for (n, reply) in self.replies_on(&on.item.media.id) {
                let q = reply.was.points[0];
                let c = point(
                    to.origin.x + to.size.width * q[0] as f32,
                    to.origin.y + to.size.height * q[1] as f32,
                );
                if compared && self.facing(Some(c)).is_none_or(|f| f.index != on.index) {
                    continue;
                }
                let r = px(tokens::BADGE / 2.);
                let spot = Bounds::new(point(c.x - r, c.y - r), gpui::size(r * 2., r * 2.));
                let card = (tokens::REPLY_CARD, reply_card_height(&reply));
                let at = clear_of(stage, spot, card, &taken);
                taken.push(Bounds::new(
                    stage.origin + at,
                    gpui::size(px(card.0), px(card.1)),
                ));
                // Every pin stays in sight: no card is laid over one.
                taken.push(spot);
                cards.push(
                    div()
                        .absolute()
                        .left(at.x)
                        .top(at.y)
                        .child(reply_card(t, n, &reply, round, &ask.asked_by))
                        .into_any_element(),
                );
            }
        }
        cards
    }

    /// Swiping, the line's grip and the other picture's name at the top
    /// right; fading, the bar that says how far the other shows, between
    /// their names.
    fn over_controls(
        &self,
        t: &Theme,
        over: &Over,
        front: &Item,
        other: &Item,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let me = cx.weak_entity();
        let tag = |d: gpui::Div| {
            d.px(px(8.))
                .py(px(4.))
                .rounded(px(tokens::RADIUS))
                .bg(alpha(t.bg, 0.78))
                .text_size(px(META))
                .text_color(t.text)
                .font_weight(FontWeight::SEMIBOLD)
        };
        match over.mode {
            Compare::Swipe => {
                let room = self
                    .rooms
                    .borrow()
                    .first()
                    .map_or(0., |b| f32::from(b.size.width));
                let grip = kit::grip_centred(
                    t,
                    "compare-swipe",
                    GripEdge::Right,
                    over.split * room,
                    (0., room),
                    window,
                    cx,
                    move |w, phase, _, cx| {
                        let _ = me.update(cx, |app, cx| {
                            app.view.split = match phase {
                                Phase::Reset => 0.5,
                                _ if room > 0. => w / room,
                                _ => 0.5,
                            };
                            cx.notify();
                        });
                    },
                );
                vec![
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(over.split * room))
                        .child(grip)
                        .into_any_element(),
                    tag(div().absolute().right(px(GAP)).top(px(GAP)))
                        .child(label(other))
                        .into_any_element(),
                ]
            }
            Compare::Fade => {
                let bar = tokens::FADE_BAR;
                let grip = kit::grip_centred(
                    t,
                    "compare-fade",
                    GripEdge::Right,
                    over.fade * bar,
                    (0., bar),
                    window,
                    cx,
                    move |w, phase, _, cx| {
                        let _ = me.update(cx, |app, cx| {
                            app.view.fade = match phase {
                                Phase::Reset => 0.5,
                                _ => w / bar,
                            };
                            cx.notify();
                        });
                    },
                );
                let name = |item: &Item, takes_marks: bool| {
                    div()
                        .when(!takes_marks, |d| d.text_color(t.dim))
                        .child(label(item))
                };
                let strip = |c: Hsla| div().w_full().h(px(4.)).rounded_full().bg(c);
                let track = div()
                    .relative()
                    .w(px(bar))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .child(strip(t.divider))
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(px(over.fade * bar))
                            .flex()
                            .items_center()
                            .child(strip(t.accent))
                            .child(grip),
                    );
                vec![
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(px(GAP))
                        .flex()
                        .justify_center()
                        .child(
                            tag(div())
                                .id("compare-fade-bar")
                                .debug_selector(|| "compare-fade-bar".into())
                                .flex()
                                .items_center()
                                .gap(px(GAP))
                                .tooltip(kit::tip(
                                    "How far the other shows · the bright name takes your marks · Space shows one, then the other",
                                ))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                // The one named brightly takes the marks.
                                .child(name(front, over.fade <= 0.5))
                                .child(track)
                                .child(name(other, over.fade > 0.5)),
                        )
                        .into_any_element(),
                ]
            }
            Compare::Side => vec![],
        }
    }

    /// A pan that keeps some of the picture in the room: however far it is
    /// dragged, it never slips out of sight.
    fn kept_in_view(&self, want: (f32, f32)) -> (f32, f32) {
        let (Some(room), Some(Some(drawn))) = (
            self.rooms.borrow().first().copied(),
            self.drawn_at.borrow().first().copied(),
        ) else {
            return want;
        };
        let (rw, rh) = (f32::from(room.size.width), f32::from(room.size.height));
        let (w, h) = (f32::from(drawn.size.width), f32::from(drawn.size.height));
        (tokens::kept(want.0, w, rw), tokens::kept(want.1, h, rh))
    }

    /// The picture seen at `p` and where on it that is, 0 to 1 across it;
    /// off it, or on one of his own, nothing.
    fn on_picture(&self, p: Point<Pixels>) -> Option<(Item, [f64; 2])> {
        let on = self.facing(Some(p)).filter(|on| !on.his)?;
        let at = across(self.drawn(on)?, p);
        (at.iter().all(|v| (0. ..=1.).contains(v))).then(|| (on.item.clone(), at))
    }

    /// Where `p` falls on the picture the mark being drawn began on,
    /// whichever is seen there; off it, its nearest edge.
    fn drawing_at(&self, p: Point<Pixels>) -> Option<[f64; 2]> {
        let media = &self.drawing.as_ref()?.media;
        let on = self.staged.iter().find(|s| &s.item.media.id == media)?;
        Some(across(self.drawn(on)?, p).map(|v| v.clamp(0., 1.)))
    }

    #[allow(clippy::too_many_arguments)]
    fn panel(
        &self,
        t: &Theme,
        slot: usize,
        item: &Item,
        shown: Shown,
        rec: Option<usize>,
        two: bool,
        mut ink: Ink,
        mut over: Option<Over>,
        controls: Vec<AnyElement>,
        places: Vec<AnyElement>,
        me: gpui::WeakEntity<Self>,
    ) -> AnyElement {
        let rooms = self.rooms.clone();
        let drawn_at = self.drawn_at.clone();
        let picture = me.clone();
        let view = self.view;
        let edge = alpha(t.term_bg, 0.85);
        let badge_text = t.term_bg;
        let line = t.text;
        let body = match shown {
            Shown::Picture(image, natural) => {
                let swiped = over.clone().filter(|o| o.mode == Compare::Swipe);
                let base = canvas(
                    move |b, _, _| b,
                    move |_, b: Bounds<Pixels>, window, cx| {
                        let sf = window.scale_factor();
                        let to = placed(b, natural, view, sf);
                        let first = (drawn_at.borrow_mut().get_mut(slot))
                            .is_some_and(|d| d.replace(to).is_none());
                        // A reply's card stands at a picture that is drawn:
                        // it comes once this frame is done.
                        if first {
                            let picture = picture.clone();
                            cx.defer(move |cx| {
                                let _ = picture.update(cx, |_, cx| cx.notify());
                            });
                        }
                        window.with_content_mask(Some(ContentMask { bounds: b }), |window| {
                            let _ = window.paint_image(
                                to,
                                to,
                                Corners::default(),
                                image.clone(),
                                0,
                                false,
                            );
                            // Swiping, the other right of the line.
                            if let Some(o) = &swiped {
                                let x = b.origin.x + b.size.width * o.split;
                                let right =
                                    Bounds::from_corners(point(x, b.origin.y), b.bottom_right());
                                let _ = window.paint_image(
                                    right,
                                    placed(b, o.natural, view, sf),
                                    Corners::default(),
                                    o.image.clone(),
                                    0,
                                    false,
                                );
                            }
                        });
                    },
                )
                .size_full();
                // Fading, the other over it, as far as the bar says.
                let faded = over.clone().filter(|o| o.mode == Compare::Fade).map(|o| {
                    div().absolute().inset_0().opacity(o.fade).child(
                        canvas(
                            move |b, _, _| b,
                            move |_, b: Bounds<Pixels>, window, _| {
                                let to = placed(b, o.natural, view, window.scale_factor());
                                window.with_content_mask(
                                    Some(ContentMask { bounds: b }),
                                    |window| {
                                        let _ = window.paint_image(
                                            to,
                                            to,
                                            Corners::default(),
                                            o.image.clone(),
                                            0,
                                            false,
                                        );
                                    },
                                );
                            },
                        )
                        .size_full(),
                    )
                });
                let split = over
                    .as_ref()
                    .filter(|o| o.mode == Compare::Swipe)
                    .map(|o| o.split);
                // A mark being drawn is seen whole, past the line too.
                let drawn = Ink {
                    drawing: ink.drawing.take(),
                    ..Ink::default()
                };
                let mut other = over
                    .as_mut()
                    .map(|o| (std::mem::take(&mut o.ink), o.natural));
                let other_drawn = other.as_mut().map(|(ink, _)| Ink {
                    drawing: ink.drawing.take(),
                    ..Ink::default()
                });
                // His marks, the swipe's line and the round before over
                // everything: each picture's where that picture is seen.
                let top = canvas(
                    move |b, _, _| b,
                    move |_, b: Bounds<Pixels>, window, cx| {
                        let to = placed(b, natural, view, window.scale_factor());
                        window.with_content_mask(Some(ContentMask { bounds: b }), |window| {
                            if let Some(split) = split {
                                let x = b.origin.x + b.size.width * split;
                                stroke(
                                    &[point(x, b.origin.y), point(x, b.bottom())],
                                    2.,
                                    line,
                                    window,
                                );
                            }
                            let sf = window.scale_factor();
                            let other = (other.as_ref())
                                .map(|(ink, natural)| (ink, placed(b, *natural, view, sf), true));
                            for (ink, to, over) in [(&ink, to, false)].into_iter().chain(other) {
                                let bounds = seen(b, split, over);
                                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                                    paint_lens(ink, to, edge, window, cx);
                                    let whole = whole_room(bounds, over);
                                    paint_ink(ink, to, whole, edge, badge_text, window, cx);
                                });
                            }
                            paint_ink(&drawn, to, b, edge, badge_text, window, cx);
                            if let Some((ink, (_, to, _))) = other_drawn.as_ref().zip(other) {
                                paint_ink(ink, to, b, edge, badge_text, window, cx);
                            }
                        });
                    },
                )
                .absolute()
                .inset_0();
                div()
                    .relative()
                    .size_full()
                    .child(base)
                    .children(faded)
                    .child(top)
                    .children(controls)
                    .into_any_element()
            }
            Shown::Waiting(w) => quiet(w, t.dim),
            Shown::Failed(w) => quiet(w, t.error),
            Shown::Elsewhere(w) => quiet(w, t.dim),
        };
        // Every panel says its room, also one whose picture is not here: the
        // columns are chosen for all of them together (`stage_room`), and by
        // a part of the room they would change with each frame, without end.
        let room = canvas(
            move |b: Bounds<Pixels>, _, cx| {
                if let Some(r) = rooms.borrow_mut().get_mut(slot)
                    && *r != b
                {
                    *r = b;
                    // What stands at a spot of the picture (a reply's card, a
                    // note) was placed from the last frame's room: placed
                    // again once this frame is done.
                    cx.defer(move |cx| {
                        let _ = me.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        let caption = caption(t, item, rec);
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(room)
            .child(body)
            .children(caption.map(|c| c.absolute().left(px(GAP)).top(px(GAP)).max_w(relative(0.8))))
            .children(places)
            .when(two && slot == 0, |d| d.border_r_1().border_color(t.divider))
            .into_any_element()
    }

    /// The document, to read and to mark by selecting its words.
    fn doc_surface(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(sheet) = self.paper_sheet(t, cx) else {
            return quiet("The document is empty".into(), t.dim);
        };
        let room = pane::scroll("doc")
            .debug_selector(|| "doc".into())
            .track_scroll(&self.doc_scroll)
            .size_full()
            .bg(t.bg)
            // A column: in a row the page would be stretched to the
            // room's height, and what runs past it would never scroll.
            .px(px(tokens::PAD))
            .pt(px(tokens::PAD))
            .child(sheet);
        div().size_full().child(room).into_any_element()
    }

    /// The page the agent made: inside the window where the system has a
    /// web view the app can lay there, else a way to the browser.
    fn page_surface(&mut self, t: &Theme, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        let Some(url) = self.page_url(item) else {
            return quiet("The page has no address".into(), t.error);
        };
        if !web_view::SHOWS_INSIDE {
            return self.page_outside(
                t,
                "This page renders inside the Desk on Windows. Here it opens in your browser: say what you think of it in your words.".into(),
                cx,
            );
        }
        if let Some(e) = self.page.failed() {
            return self.page_outside(t, format!("The page did not open here: {}", e.message), cx);
        }
        let said = self.page_said.clone();
        let files = self.page_files.clone();
        self.page
            .element(url, move || WebViewSetup {
                data_dir: std::env::var_os("LOCALAPPDATA")
                    .map(|d| std::path::PathBuf::from(d).join("Ahjo").join("desk-web")),
                script: Some(crate::page::LAYER.into()),
                on_files: Some(Box::new(move |paths| {
                    let _ = files.try_send(paths);
                })),
                on_message: Some(Box::new(move |m| {
                    let _ = said.try_send(m);
                })),
                ..WebViewSetup::default()
            })
            .into_any_element()
    }

    fn page_outside(&self, t: &Theme, why: String, cx: &mut Context<Self>) -> AnyElement {
        div()
            .size_full()
            .on_popup(MouseButton::Right, DeskApp::on_right(Target::Page, cx))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(GAP))
            .p(px(tokens::PAD))
            .child(
                div()
                    .max_w(px(tokens::READING / 1.6))
                    .text_size(px(META))
                    .text_color(t.text2)
                    .child(why),
            )
            .child(
                button(t, "open-page-big", "Open the page", Kind::Primary)
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.open_media(cx))),
            )
            .into_any_element()
    }

    /// Play, step and the track of a clip, under the surface; the clip's
    /// marks are ticks on its track.
    fn transport(&mut self, t: &Theme, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        let track = self.track.clone();
        let ticks: Vec<(u64, Hsla, bool)> = self
            .marks()
            .iter()
            .filter(|m| m.media.as_deref() == Some(item.media.id.as_str()))
            .filter_map(|m| {
                Some((
                    m.frame?,
                    rgb(tokens::ink(m.color.as_deref())),
                    self.selected.as_deref() == Some(&m.id),
                ))
            })
            .collect();
        let Some((_, p)) = self.player.as_ref() else {
            return div().h(px(tokens::TRANSPORT)).into_any_element();
        };
        let n = p.frames().max(1);
        let at = p.at;
        let played = (at as f32 + 1.) / n as f32;
        let words = format!(
            "frame {} of {}  ·  {} of {}  ·  {:.0} fps",
            at + 1,
            n,
            marks::clock(p.seconds(at)),
            marks::clock(p.seconds(n)),
            p.clip.fps
        );
        let playing = p.playing;
        let silent = p.silent.clone();
        let (accent, divider) = (t.accent, t.divider);
        let ticks = ticks.into_iter().map(|(f, c, on)| {
            div()
                .absolute()
                .top(px(-4.))
                .h(px(tokens::TRACK_H + 8.))
                .w(px(if on {
                    tokens::TICK_W * 2.
                } else {
                    tokens::TICK_W
                }))
                .left(relative(f as f32 / n as f32))
                .rounded(px(tokens::TICK_RADIUS))
                .bg(c)
        });
        // A clip whose sound will not play says so on a line of its own
        // above the bar, where its reason has room.
        let note = silent.map(|why| {
            div()
                .id("silent")
                .debug_selector(|| "silent".into())
                .px(px(GAP))
                .pt(px(GAP_SMALL))
                .truncate()
                .text_size(px(META))
                .text_color(t.error)
                .tooltip(kit::tip(format!("No sound: {why}")))
                .child(format!("No sound: {why}"))
        });
        let bar = div()
            .h(px(tokens::TRANSPORT))
            .flex_none()
            .px(px(GAP))
            .flex()
            .items_center()
            .gap(px(GAP))
            .bg(t.surface)
            .child(
                button(
                    t,
                    "play",
                    if playing { "Pause" } else { "Play" },
                    Kind::Plain,
                )
                .tooltip(kit::tip("Space · ← → a frame · Shift a second"))
                .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.toggle_play(cx))),
            )
            .child(
                button(t, "back", "‹", Kind::Quiet)
                    .tooltip(kit::tip("A frame back (←)"))
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.step_frames(-1, cx))),
            )
            .child(
                button(t, "on", "›", Kind::Quiet)
                    .tooltip(kit::tip("A frame on (→)"))
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.step_frames(1, cx))),
            )
            .child(
                div()
                    .id("track")
                    .flex_1()
                    .min_w(px(tokens::TRACK_MIN))
                    .h(px(tokens::TRANSPORT))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(tokens::TRACK_H))
                            .rounded_full()
                            .bg(divider)
                            .child(
                                canvas(
                                    move |b, _, _| b,
                                    move |_, b, _, _| *track.borrow_mut() = Some(b),
                                )
                                .absolute()
                                .size_full(),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top_0()
                                    .h_full()
                                    .w(relative(played))
                                    .rounded_full()
                                    .bg(accent),
                            )
                            .children(ticks),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|app, e: &MouseDownEvent, _, cx| {
                            let b = *app.track.borrow();
                            if let Some(b) = b {
                                let f =
                                    f32::from(e.position.x - b.left()) / f32::from(b.size.width);
                                app.seek_fraction(f, cx);
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(|app, e: &MouseMoveEvent, _, cx| {
                        if e.pressed_button != Some(MouseButton::Left) {
                            return;
                        }
                        let b = *app.track.borrow();
                        if let Some(b) = b
                            && b.contains(&point(e.position.x, b.center().y))
                        {
                            let f = f32::from(e.position.x - b.left()) / f32::from(b.size.width);
                            app.seek_fraction(f, cx);
                        }
                    })),
            )
            .child(
                // Narrow, the track keeps room to seek and the words end
                // in an ellipsis.
                div()
                    .flex_shrink(1.)
                    .min_w_0()
                    .truncate()
                    .text_size(px(META))
                    .text_color(t.text2)
                    .child(words),
            );
        div()
            .flex_none()
            .flex()
            .flex_col()
            .bg(t.surface)
            .border_t_1()
            .border_color(t.divider)
            .children(note)
            .child(bar)
            .into_any_element()
    }

    /// Everything the ask shows, small, under the surface: the one shown
    /// is outlined, the one beside it fainter.
    #[allow(clippy::too_many_arguments)]
    fn film(
        &mut self,
        t: &Theme,
        ask: &Ask,
        desk: usize,
        items: &[Item],
        slots: &[usize],
        rec: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // One thing shown has nothing to choose between: no strip.
        if items.len() < 2 {
            return None;
        }
        let comparable = items
            .iter()
            .filter(|i| matches!(i.kind(), Some(MediaKind::Image | MediaKind::Video)))
            .count()
            > 1;
        let mut thumbs = Vec::new();
        let marked: Vec<String> = self.marks().into_iter().filter_map(|m| m.media).collect();
        for (i, item) in items.iter().enumerate() {
            let pic = match item.kind() {
                Some(MediaKind::Image) => match self.picture(desk, ask, &item.media, cx) {
                    Some(Pic::Ready { image, .. }) => Some(image.clone()),
                    _ => None,
                },
                Some(MediaKind::Video) => self
                    .player
                    .as_mut()
                    .filter(|(k, _)| {
                        *k == format!("{desk}/{}/{}/{}", ask.id, ask.round(), item.media.id)
                    })
                    .and_then(|(_, p)| p.image()),
                _ => None,
            };
            let on = slots.first() == Some(&i);
            let beside = slots.get(1) == Some(&i);
            let is_rec = item.option.is_some() && item.option == rec;
            let word = match item.kind() {
                None | Some(MediaKind::Text) => "Doc",
                Some(MediaKind::Video | MediaKind::OtherVideo) => "Clip",
                Some(MediaKind::Page) => "Page",
                _ => "",
            };
            let label: SharedString = match (item.tag.is_empty(), word.is_empty()) {
                (true, _) => word.into(),
                (false, true) => item.tag.clone().into(),
                (false, false) => format!("{} {word}", item.tag).into(),
            };
            let has_marks = marked.contains(&item.media.id);
            thumbs.push(
                div()
                    .id(("film", i))
                    .relative()
                    .flex_none()
                    .w(px(tokens::STRIP_THUMB_W))
                    .h_full()
                    .rounded(px(tokens::RADIUS))
                    .overflow_hidden()
                    .border_2()
                    .border_color(if on {
                        t.accent
                    } else if beside {
                        alpha(t.accent, 0.4)
                    } else {
                        t.divider
                    })
                    .bg(t.raised)
                    .cursor_pointer()
                    .children(pic.map(|image| img(image).size_full().object_fit(ObjectFit::Cover)))
                    .when(!label.is_empty(), |d| {
                        d.child(
                            div()
                                .absolute()
                                .left(px(4.))
                                .bottom(px(4.))
                                .px(px(4.))
                                .rounded(px(ahjo_app_kit::theme::size::RADIUS_TAG))
                                .bg(if is_rec { t.accent } else { alpha(t.bg, 0.8) })
                                .text_color(if is_rec { t.on_accent() } else { t.text })
                                .text_size(px(CAP_TEXT))
                                .font_weight(FontWeight::BOLD)
                                .child(label),
                        )
                    })
                    .when(has_marks, |d| {
                        d.child(
                            div()
                                .absolute()
                                .right(px(4.))
                                .top(px(4.))
                                .size(px(tokens::PIN))
                                .rounded_full()
                                .bg(rgb(tokens::MARK_INK)),
                        )
                    })
                    .tooltip(kit::tip(if item.media.caption.is_empty() {
                        item.media.file_name().to_string()
                    } else {
                        item.media.caption.clone()
                    }))
                    .on_popup(MouseButton::Right, DeskApp::on_right(Target::Item(i), cx))
                    .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.show_item(i, cx))),
            );
        }
        let side = self.view.side;
        let now = self.compare_mode();
        Some(
        div()
            .h(px(tokens::STRIP_H + 2. * GAP_SMALL))
            .flex_none()
            .px(px(GAP))
            .py(px(GAP_SMALL))
            .flex()
            .gap(px(GAP_SMALL))
            .bg(t.surface)
            .border_t_1()
            .border_color(t.divider)
            // Many pictures scroll along the strip; how it is shown keeps
            // its place at the right.
            .child(
                pane::scroll_x("film")
                    .track_scroll(&self.film_scroll)
                    .flex_1()
                    .h_full()
                    .gap(px(GAP_SMALL))
                    .children(thumbs),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(GAP))
                    .when(comparable && side, |d| {
                        d.children(Compare::ALL.map(|mode| {
                            kit::option(t, SharedString::from(format!("compare-{}", mode.name())), mode.name(), mode == now)
                                .text_size(px(META))
                                .debug_selector(move || format!("compare-{}", mode.name()))
                                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                                    app.set_compare(mode, cx)
                                }))
                        }))
                    })
                    .when(comparable, |d| {
                        d.child(
                            button(
                                t,
                                "compare",
                                if side { "One" } else { "Compare" },
                                Kind::Quiet,
                            )
                            .tooltip(kit::tip(
                                "C · as the ask says: a line swiped across, one faded over the other, or side by side · F swaps them",
                            ))
                            .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.toggle_side(cx))),
                        )
                    }),
            )
            .into_any_element(),
        )
    }
}

/// Where a file can be dropped on a panel to be compared there: the place of
/// each of `media`, the first left of `split`, the other right of it. One
/// alone has the whole panel. A place shows itself only under what is dragged.
fn drop_places(
    t: &Theme,
    media: Vec<String>,
    split: f32,
    cx: &mut Context<DeskApp>,
) -> Vec<AnyElement> {
    let lit = alpha(t.accent, tokens::DROP_LIT);
    let two = media.len() > 1;
    let place = |(n, media): (usize, String)| {
        let (from, to) = match (two, n) {
            (false, _) => (0., 1.),
            (true, 0) => (0., split),
            (true, _) => (split, 1.),
        };
        let name = format!("drop-{media}");
        div()
            .debug_selector(move || name)
            .absolute()
            .top_0()
            .bottom_0()
            .left(relative(from))
            .w(relative(to - from))
            .drag_over::<gpui::ExternalPaths>(move |d, _, _, _| d.bg(lit))
            .on_drop(cx.listener(move |app, paths: &gpui::ExternalPaths, _, cx| {
                app.drop_at(Some(media.clone()), paths.paths(), cx)
            }))
            .into_any_element()
    };
    media.into_iter().enumerate().map(place).collect()
}

/// What a picture is called where two are compared: its option's letter
/// and caption, else its file's name.
fn label(item: &Item) -> String {
    match (item.tag.as_str(), item.media.caption.as_str()) {
        ("", "") => item.media.file_name().to_string(),
        (tag, "") => tag.to_string(),
        ("", caption) => caption.to_string(),
        (tag, caption) => format!("{tag} · {caption}"),
    }
}

/// The agent's reply at his pin: what he said in the round before, and
/// what the agent did with it this round.
/// What he said with the mark the reply answers.
fn reply_said(reply: &Reply) -> String {
    if reply.was.text.trim().is_empty() {
        marks::what(&reply.was, None)
    } else {
        reply.was.text.clone()
    }
}

/// About how tall a reply's card stands, from its words, before it is laid
/// out: enough for its cards to be placed clear of each other.
fn reply_card_height(reply: &Reply) -> f32 {
    let per_line = ((tokens::REPLY_CARD - 2. * GAP) / tokens::REPLY_CHAR)
        .floor()
        .max(1.);
    let lines = |words: &str| (words.chars().count() as f32 / per_line).ceil().max(1.);
    let words = lines(&reply_said(reply)) + lines(&reply.text);
    2. * GAP + tokens::REPLY_CARD_FRAME + words * tokens::REPLY_LINE
}

/// Where a card goes beside `spot` (both in the window) without covering
/// a card or pin already `taken`: under or over the spot as `beside_in`
/// places it, else to its left or right; the first place that is clear,
/// or the one that covers least when none is. Answered from the room's
/// corner.
fn clear_of(
    room: Bounds<Pixels>,
    spot: Bounds<Pixels>,
    card: (f32, f32),
    taken: &[Bounds<Pixels>],
) -> Point<Pixels> {
    let (w, h) = (px(card.0), px(card.1));
    let edge = px(GAP);
    let gap = px(GAP_SMALL);
    let first = beside_in(room, spot, card);
    let middle = spot.center().y - h / 2.;
    let others = [
        point(first.x + room.left(), spot.bottom() + gap),
        point(first.x + room.left(), spot.top() - gap - h),
        point(spot.left() - gap - w, middle),
        point(spot.right() + gap, middle),
    ]
    .into_iter()
    .map(|p| {
        point(
            p.x.min(room.right() - w - edge).max(room.left() + edge) - room.left(),
            p.y.min(room.bottom() - h - edge).max(room.top() + edge) - room.top(),
        )
    });
    let covered = |at: &Point<Pixels>| {
        let b = Bounds::new(room.origin + *at, gpui::size(w, h));
        taken
            .iter()
            .map(|t| {
                let o = t.intersect(&b);
                f32::from(o.size.width.max(px(0.))) * f32::from(o.size.height.max(px(0.)))
            })
            .sum::<f32>()
    };
    // The first that covers nothing, else the one that covers least.
    std::iter::once(first)
        .chain(others)
        .map(|at| (covered(&at), at))
        .fold(
            None,
            |best: Option<(f32, Point<Pixels>)>, (c, at)| match best {
                Some((b, _)) if b <= c => best,
                _ => Some((c, at)),
            },
        )
        .map_or(first, |(_, at)| at)
}

fn reply_card(t: &Theme, n: usize, reply: &Reply, round: u32, asker: &str) -> AnyElement {
    let said = reply_said(reply);
    let who = |words: String| {
        div()
            .text_color(t.text2)
            .text_size(px(META))
            .child(select::words(words))
    };
    div()
        .id(SharedString::from(format!("reply-{}", reply.mark)))
        .debug_selector({
            let mark = reply.mark.clone();
            move || format!("reply-card-{mark}")
        })
        .occlude()
        .w(px(tokens::REPLY_CARD))
        .flex()
        .flex_col()
        .gap(px(4.))
        .p(px(GAP))
        .rounded(px(tokens::RADIUS + 2.))
        .border_1()
        .border_color(t.divider)
        .bg(alpha(t.surface, 0.97))
        .shadow_lg()
        .text_color(t.text)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(who(format!(
            "you · round {} · mark {n}",
            round.saturating_sub(1).max(1)
        )))
        .child(select::label("said", said))
        .child(div().my(px(4.)).h(px(1.)).bg(t.divider))
        .child(who(format!(
            "{asker} · round {round}{}",
            if reply.done { " · done" } else { "" }
        )))
        .child(select::label("reply", reply.text.clone()))
        .into_any_element()
}

/// A tool's icon.
/// Where a mark's card stands inside `room` (both in the window), placed
/// as a popup is beside what was clicked (`popup::beside`): under `spot`,
/// hung from its left edge in the room's left half and from its right edge
/// in the right half, above it when there is no room below, and kept
/// inside the room. Answered from the room's corner.
fn beside_in(room: Bounds<Pixels>, spot: Bounds<Pixels>, card: (f32, f32)) -> Point<Pixels> {
    let (w, h) = (px(card.0), px(card.1));
    let edge = px(GAP);
    let x = if spot.center().x > room.center().x {
        spot.right() - w
    } else {
        spot.left()
    };
    let below = spot.bottom() + px(GAP_SMALL);
    let y = if below + h > room.bottom() - edge {
        spot.top() - px(GAP_SMALL) - h
    } else {
        below
    };
    let x = x.min(room.right() - w - edge).max(room.left() + edge);
    let y = y.min(room.bottom() - h - edge).max(room.top() + edge);
    point(x - room.left(), y - room.top())
}

/// The part of a panel's `room` a picture is seen in: all of it, or its
/// side of the line that `split`s it.
fn seen(room: Bounds<Pixels>, split: Option<f32>, over: bool) -> Bounds<Pixels> {
    let Some(split) = split else { return room };
    let line = room.origin.x + room.size.width * split;
    if over {
        Bounds::from_corners(point(line, room.origin.y), room.bottom_right())
    } else {
        Bounds::from_corners(room.origin, point(line, room.bottom()))
    }
}

/// Where in `seen` the number of a note on the whole may stand: under the
/// other picture's name, which has the top right corner.
fn whole_room(seen: Bounds<Pixels>, over: bool) -> Bounds<Pixels> {
    let named = px(if over { GAP + tokens::BADGE } else { 0. });
    Bounds::from_corners(
        point(seen.origin.x, seen.origin.y + named),
        seen.bottom_right(),
    )
}

/// `p` as shares of `b`'s width and height, from its top left.
fn across(b: Bounds<Pixels>, p: Point<Pixels>) -> [f64; 2] {
    let x = f32::from(p.x - b.origin.x) / f32::from(b.size.width).max(1.);
    let y = f32::from(p.y - b.origin.y) / f32::from(b.size.height).max(1.);
    [f64::from(x), f64::from(y)]
}

/// Where a picture `natural` pixels big is drawn in `room` as `view`
/// shows it: fitted, or at its scale and moved by its pan.
fn placed(room: Bounds<Pixels>, natural: (f32, f32), view: View, sf: f32) -> Bounds<Pixels> {
    let s = if view.fit {
        fit_scale(room, natural, sf)
    } else {
        view.scale
    };
    let pan = if view.fit { (0., 0.) } else { view.pan };
    let (w, h) = (natural.0 * s / sf, natural.1 * s / sf);
    let c = room.center();
    Bounds::new(
        point(c.x + px(pan.0 - w / 2.), c.y + px(pan.1 - h / 2.)),
        gpui::size(px(w), px(h)),
    )
}

fn tool_icon(tool: Tool) -> Icon {
    match tool {
        Tool::Look => Icon::Look,
        Tool::Pin => Icon::Pin,
        Tool::Box => Icon::Box,
        Tool::Arrow => Icon::Arrow,
        Tool::Pen => Icon::Pen,
    }
}

/// A mark as drawn: its kind, its points on the window, its ink, whether
/// it is selected, its number (none while being drawn).
type Shape = (String, Vec<Point<Pixels>>, Hsla, bool, Option<usize>);

/// The marks over a picture drawn at `to`: each in its ink over a dark
/// edge so it reads on any picture, the selected one heavier, each with
/// its number. A note on the whole stands in the part of `room` it covers.
fn paint_ink(
    ink: &Ink,
    to: Bounds<Pixels>,
    room: Bounds<Pixels>,
    edge: Hsla,
    badge_text: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let at = |p: [f64; 2]| {
        point(
            to.origin.x + to.size.width * p[0] as f32,
            to.origin.y + to.size.height * p[1] as f32,
        )
    };
    let mut shapes: Vec<Shape> = ink
        .marks
        .iter()
        .map(|(n, m, on)| {
            (
                if marks::is_whole(m) {
                    "whole".into()
                } else if let Some(stamp) = m.stamp {
                    format!("stamp-{}", stamp_word(stamp))
                } else {
                    m.kind.clone()
                },
                m.points.iter().map(|p| at(*p)).collect(),
                rgb(tokens::ink(m.color.as_deref())),
                *on,
                Some(*n),
            )
        })
        .collect();
    if let Some(d) = &ink.drawing {
        let kind = match d.tool {
            Tool::Box => "box",
            Tool::Arrow => "arrow",
            Tool::Pen => "pen",
            _ => "pin",
        };
        shapes.push((
            kind.into(),
            d.points.iter().map(|p| at(*p)).collect(),
            rgb(tokens::MARK_INK),
            true,
            None,
        ));
    }
    for (kind, points, color, on, n) in shapes {
        let w = if on {
            tokens::MARK_LINE_ON
        } else {
            tokens::MARK_LINE
        };
        // A note on the whole: its number inside the top right corner, and,
        // selected, a frame around all of it.
        if kind == "whole" {
            if on {
                for (width, c) in [(w + tokens::MARK_EDGE, edge), (w, color)] {
                    window.paint_quad(quad(
                        to,
                        px(2.),
                        transparent_black(),
                        px(width),
                        c,
                        BorderStyle::Solid,
                    ));
                }
            }
            if let Some(n) = n {
                // Top right: a caption may stand over the top left.
                let part = to.intersect(&room);
                let inside = point(
                    part.right() - px(GAP + tokens::BADGE + tokens::PIN),
                    part.origin.y + px(tokens::BADGE + tokens::PIN / 2. + GAP),
                );
                badge(n, inside, color, badge_text, edge, window, cx);
            }
            continue;
        }
        // A stamp: its sign at the spot, its number beside the sign.
        if let (Some(stamp), Some(p)) = (kind.strip_prefix("stamp-"), points.first()) {
            for (width, c) in [(w + tokens::MARK_EDGE, edge), (w, color)] {
                paint_stamp(stamp, *p, width, c, window);
            }
            if let Some(n) = n {
                let beside = point(
                    p.x + px(tokens::STAMP - tokens::PIN),
                    p.y - px(tokens::STAMP / 2.),
                );
                badge(n, beside, color, badge_text, edge, window, cx);
            }
            continue;
        }
        for (width, c) in [(w + tokens::MARK_EDGE, edge), (w, color)] {
            match (kind.as_str(), points.as_slice()) {
                ("box" | "region", [a, b, ..]) => {
                    let r = Bounds::from_corners(
                        point(a.x.min(b.x), a.y.min(b.y)),
                        point(a.x.max(b.x), a.y.max(b.y)),
                    );
                    let grow = px((width - w) / 2.);
                    let r = Bounds::from_corners(
                        point(r.origin.x - grow, r.origin.y - grow),
                        point(
                            r.origin.x + r.size.width + grow,
                            r.origin.y + r.size.height + grow,
                        ),
                    );
                    window.paint_quad(quad(
                        r,
                        px(2.),
                        transparent_black(),
                        px(width),
                        c,
                        BorderStyle::Solid,
                    ));
                }
                ("arrow", [a, b, ..]) => {
                    stroke(&[*a, *b], width, c, window);
                    let (dx, dy) = (f32::from(b.x - a.x), f32::from(b.y - a.y));
                    let len = dx.hypot(dy).max(1.);
                    let (ux, uy) = (dx / len, dy / len);
                    let head = 6. * w;
                    for side in [-1f32, 1.] {
                        let tip = point(
                            b.x - px(head * ux - side * head * 0.5 * uy),
                            b.y - px(head * uy + side * head * 0.5 * ux),
                        );
                        stroke(&[tip, *b], width, c, window);
                    }
                }
                (_, [_, _, ..]) => stroke(&points, width, c, window),
                (_, [p]) => {
                    let r = tokens::PIN + (width - w) / 2.;
                    window.paint_quad(
                        fill(
                            Bounds::new(
                                point(p.x - px(r), p.y - px(r)),
                                gpui::size(px(2. * r), px(2. * r)),
                            ),
                            c,
                        )
                        .corner_radii(px(r)),
                    );
                }
                _ => {}
            }
        }
        if let (Some(n), Some(p)) = (n, points.first()) {
            badge(n, *p, color, badge_text, edge, window, cx);
        }
    }
    // The agent's replies, at the spots of his marks of the round before:
    // a plate with his mark's number, hollow once dealt with.
    let ink_color = rgb(tokens::MARK_INK);
    for (n, p, done) in &ink.replies {
        let c = at(*p);
        let r = tokens::BADGE / 2.;
        let spot = Bounds::new(
            point(c.x - px(r), c.y - px(r)),
            gpui::size(px(2. * r), px(2. * r)),
        );
        if *done {
            window.paint_quad(quad(
                spot,
                px(r),
                edge,
                px(2.),
                ink_color,
                BorderStyle::Solid,
            ));
            plate_number(*n, spot, ink_color, window, cx);
        } else {
            window.paint_quad(quad(
                spot,
                px(r),
                ink_color,
                px(1.),
                edge,
                BorderStyle::Solid,
            ));
            plate_number(*n, spot, badge_text, window, cx);
        }
    }
}

/// The round before, through a circle around the held reply pin, with
/// which round it is under it.
fn paint_lens(ink: &Ink, to: Bounds<Pixels>, edge: Hsla, window: &mut Window, cx: &mut App) {
    let Some((image, round, p)) = &ink.lens else {
        return;
    };
    let c = point(
        to.origin.x + to.size.width * p[0] as f32,
        to.origin.y + to.size.height * p[1] as f32,
    );
    let r = px(tokens::LENS);
    let circle = Bounds::new(point(c.x - r, c.y - r), gpui::size(r * 2., r * 2.));
    let ring = px(tokens::MARK_EDGE * 2.);
    let outer = Bounds::new(
        point(circle.origin.x - ring, circle.origin.y - ring),
        gpui::size(
            circle.size.width + ring * 2.,
            circle.size.height + ring * 2.,
        ),
    );
    window.paint_quad(fill(outer, edge).corner_radii(r + ring));
    // Drawn where this round's picture is: the same spot, as it was.
    let _ = window.paint_image(circle, to, Corners::all(r), image.clone(), 0, false);
    let ink_color = rgb(tokens::MARK_INK);
    window.paint_quad(quad(
        circle,
        r,
        transparent_black(),
        px(tokens::MARK_LINE),
        ink_color,
        BorderStyle::Solid,
    ));
    let words: SharedString = format!("round {round}").into();
    let w = px(tokens::BADGE * 3.);
    let h = px(tokens::BADGE * 0.8);
    let label = Bounds::new(
        point(c.x - w / 2., circle.bottom() - h * 1.6),
        gpui::size(w, h),
    );
    window.paint_quad(fill(label, edge).corner_radii(px(tokens::RADIUS)));
    paint_words(words, label, ink_color, window, cx);
}

/// A stamp's sign about `p`: a heart (keep), a cross (lose) or a
/// question mark (unclear), stroked `width` wide.
fn paint_stamp(stamp: &str, p: Point<Pixels>, width: f32, color: Hsla, window: &mut Window) {
    let s = tokens::STAMP;
    let at = |x: f32, y: f32| point(p.x + px(x * s), p.y + px(y * s));
    match stamp {
        "keep" => {
            // The heart curve, from 16 sin³t and 13 cos t − 5 cos 2t − 2 cos 3t − cos 4t.
            let points: Vec<Point<Pixels>> = (0..=48)
                .map(|i| {
                    let t = i as f32 / 48. * std::f32::consts::TAU;
                    let x = 16. * t.sin().powi(3);
                    let y =
                        13. * t.cos() - 5. * (2. * t).cos() - 2. * (3. * t).cos() - (4. * t).cos();
                    at(x / 17., -(y + 2.) / 17.)
                })
                .collect();
            stroke(&points, width, color, window);
        }
        "lose" => {
            stroke(&[at(-0.8, -0.8), at(0.8, 0.8)], width, color, window);
            stroke(&[at(0.8, -0.8), at(-0.8, 0.8)], width, color, window);
        }
        _ => {
            // A hook over the top, down to the middle, and a dot below.
            let mut points: Vec<Point<Pixels>> = (0..=24)
                .map(|i| {
                    let a = std::f32::consts::PI * (1. + 1.5 * i as f32 / 24.);
                    at(0.45 * a.cos(), -0.4 + 0.45 * a.sin())
                })
                .collect();
            points.push(at(0., 0.3));
            stroke(&points, width, color, window);
            let r = px(width * 0.9);
            let dot = at(0., 0.8);
            window.paint_quad(
                fill(
                    Bounds::new(point(dot.x - r, dot.y - r), gpui::size(r * 2., r * 2.)),
                    color,
                )
                .corner_radii(r),
            );
        }
    }
}

fn stamp_word(stamp: crate::model::Stamp) -> &'static str {
    match stamp {
        crate::model::Stamp::Keep => "keep",
        crate::model::Stamp::Lose => "lose",
        crate::model::Stamp::Unclear => "unclear",
    }
}

fn stroke(points: &[Point<Pixels>], width: f32, color: Hsla, window: &mut Window) {
    let mut path = PathBuilder::stroke(px(width));
    path.move_to(points[0]);
    for p in &points[1..] {
        path.line_to(*p);
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// A mark's number on a round plate beside where it starts.
fn badge(
    n: usize,
    at: Point<Pixels>,
    color: Hsla,
    text: Hsla,
    edge: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let size = tokens::BADGE;
    let origin = point(at.x + px(tokens::PIN), at.y - px(size + tokens::PIN / 2.));
    let plate = Bounds::new(origin, gpui::size(px(size), px(size)));
    window.paint_quad(quad(
        plate,
        px(size / 2.),
        color,
        px(1.),
        edge,
        BorderStyle::Solid,
    ));
    plate_number(n, plate, text, window, cx);
}

/// A number centred on a round plate.
fn plate_number(n: usize, plate: Bounds<Pixels>, text: Hsla, window: &mut Window, cx: &mut App) {
    paint_words(n.to_string().into(), plate, text, window, cx);
}

/// A few bold words centred in `inside`.
fn paint_words(
    words: SharedString,
    inside: Bounds<Pixels>,
    text: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let origin = inside.origin;
    let size = f32::from(inside.size.height);
    let run = TextRun {
        len: words.len(),
        font: Font {
            weight: FontWeight::BOLD,
            ..font(FAMILY)
        },
        color: text,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(words, px(tokens::BADGE_TEXT), &[run], None);
    let _ = line.paint(
        point(
            origin.x,
            origin.y + px((size - tokens::BADGE_TEXT * 1.3) / 2.),
        ),
        px(tokens::BADGE_TEXT * 1.3),
        TextAlign::Center,
        Some(inside.size.width),
        window,
        cx,
    );
}

pub(crate) fn quiet(words: String, colour: Hsla) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(tokens::PAD))
        .text_size(px(META))
        .text_color(colour)
        .child(words)
        .into_any_element()
}
