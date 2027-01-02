//! What a right click opens, on everything in the Desk: a menu beside the
//! pointer of what can be done to the thing under it, each act with the
//! key that does it too. On the surface a right click is also the way to
//! say something about a spot without picking a tool first: "Note here"
//! pins it and opens the note there.

use crate::app::{Aim, DeskApp, Item, Key};
use crate::marks::{self, Tool};
use crate::model::{Compare, Form, MediaKind, Stamp};
use crate::paper;
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::popup::Spot;
use gpui::{App, Context, Pixels, Point, Window};

/// What owns the Desk's right-click menus on its frame.
const CONTEXT: &str = "desk-context";

/// The thing a right click was on.
#[derive(Clone)]
pub enum Target {
    /// The picture or clip under the pointer, or in front when none is: the
    /// spot on it (0 to 1 across), if the click was on it, and the mark
    /// there.
    Surface {
        item: Option<Item>,
        at: Option<[f64; 2]>,
        mark: Option<String>,
    },
    /// His own picture, compared in the place of this media.
    StandIn(String),
    /// The document, at its character.
    Paper(usize),
    /// A published page, shown here or in the browser.
    Page,
    /// One of his marks, in the list of them.
    Mark(String),
    /// An option's card: a grill's question's, or the ask's.
    Choice {
        question: Option<usize>,
        option: usize,
    },
    /// An item in the film strip.
    Item(usize),
    /// An ask in the list.
    Ask(Key),
    /// A desk's tile on the rail, or the tile for every desk.
    Desk(Option<usize>),
    /// An attached text.
    Written,
    /// Words shown in the conversation: an agent's, his, a comment.
    Words(String),
}

impl DeskApp {
    /// What `.on_popup(MouseButton::Right, …)` takes: the menu for
    /// `target`, hanging from the row, tile, card or mark pressed; for
    /// words or the page, at the press.
    pub fn on_right(
        target: Target,
        cx: &mut Context<Self>,
    ) -> impl Fn(Spot, &mut Window, &mut App) + 'static {
        let me = cx.weak_entity();
        move |spot, _, cx| {
            cx.stop_propagation();
            // Words and the page can be tall: hung from their foot, the
            // menu would stand far below the press.
            let spot = match target {
                Target::Words(_) | Target::Page | Target::Written => Spot::point(spot.pressed()),
                _ => spot,
            };
            let _ = me.update(cx, |app, cx| app.context_menu(target.clone(), spot, cx));
        }
    }

    /// Opens the menu for `target` from `spot`.
    pub fn context_menu(&mut self, target: Target, spot: Spot, cx: &mut Context<Self>) {
        // A link under the pointer, and words selected in the
        // conversation, come first.
        let mut rows = self.prose_rows(spot.pressed(), &target);
        rows.extend(match target {
            Target::Surface { item, at, mark } => self.surface_rows(item, at, mark, cx),
            Target::StandIn(media) => self.stand_in_rows(&media, cx),
            Target::Paper(at) => self.paper_rows(at, cx),
            Target::Page => self.page_rows(cx),
            Target::Written => self.written_rows(spot.pressed()),
            Target::Mark(id) => self.mark_rows_menu(&id, cx),
            Target::Choice { question, option } => self.choice_rows(question, option, cx),
            Target::Item(i) => self.item_rows(i, cx),
            Target::Ask(key) => self.ask_rows(key, cx),
            Target::Desk(d) => self.desk_rows(d, cx),
            Target::Words(words) => vec![copy_row("Copy these words", words)],
        });
        if rows.is_empty() {
            return;
        }
        self.frame
            .update(cx, |f, cx| f.menu_on(CONTEXT, rows, spot, false, cx));
    }

    /// The link at `at` in the conversation's words, to open or copy, and
    /// the words selected there, when `target` is in the conversation.
    fn prose_rows(&self, at: Point<Pixels>, target: &Target) -> Vec<MenuRow> {
        let prose = self.prose.borrow();
        let mut rows = vec![];
        if let Some(url) = prose.link_at(at) {
            let to = url.clone();
            rows.push(MenuRow::new("Open link", move |_, cx| cx.open_url(&to)));
            rows.push(copy_row("Copy link", url));
        }
        let said = matches!(target, Target::Words(_) | Target::Choice { .. });
        if let Some(words) = prose.copied().filter(|_| said) {
            rows.push(
                MenuRow::new("Copy", move |_, cx| {
                    ahjo_app_kit::widgets::select::copy(words.clone(), cx)
                })
                .chord("Ctrl C"),
            );
        }
        if !rows.is_empty() {
            rows.push(MenuRow::rule());
        }
        rows
    }

    /// A right-click menu is open.
    pub fn context_open(&self, cx: &App) -> bool {
        self.frame.read(cx).stack.iter().any(|s| {
            matches!(s, ahjo_app_kit::frame::Surface::Popup(p) if p.name().starts_with(CONTEXT))
        })
    }

    /// His picture in the place of `media`: it takes no marks, and leaves
    /// with one row.
    fn stand_in_rows(&self, media: &str, cx: &mut Context<Self>) -> Vec<MenuRow> {
        let Some(id) = self.stand_in(media).filter(|_| !self.read_only()) else {
            return vec![];
        };
        let act = Act(cx.weak_entity());
        vec![MenuRow::new(
            "Take your picture out",
            act.run(move |app, cx| app.unpaste(&id, cx)),
        )]
    }

    /// The picture or clip `item`: the mark under the pointer, a note
    /// pinned where it was, the tools, and how it is shown.
    fn surface_rows(
        &mut self,
        item: Option<Item>,
        spot: Option<[f64; 2]>,
        mark: Option<String>,
        cx: &mut Context<Self>,
    ) -> Vec<MenuRow> {
        let me = cx.weak_entity();
        let act = Act(me.clone());
        let fixed = self.read_only();
        let mut rows = vec![];
        if let Some(id) = &mark
            && let Some((n, m)) = self.numbered().into_iter().find(|(_, m)| &m.id == id)
        {
            rows.extend(self.one_mark_rows(n, &m.id, fixed, &act));
            rows.push(MenuRow::rule());
        }
        let markable = item
            .as_ref()
            .is_some_and(|i| matches!(i.kind(), Some(MediaKind::Image | MediaKind::Video)));
        if !fixed && markable {
            // His word on the spot, without words: the first rows (AH42).
            if let (Some(p), Some(item)) = (spot, &item) {
                for stamp in Stamp::ALL {
                    let media = item.media.id.clone();
                    rows.push(MenuRow::new(
                        stamp.name(),
                        act.run(move |app, cx| app.stamp_at(&media, p, stamp, cx)),
                    ));
                }
                rows.push(MenuRow::rule());
            }
            if let (Some(p), Some(item)) = (spot, &item) {
                let media = item.media.id.clone();
                rows.push(MenuRow::new(
                    "Note here",
                    act.run(move |app, cx| app.note_at(&media, p, cx)),
                ));
            }
            if let Some(item) = item.clone() {
                rows.push(
                    MenuRow::new(
                        "Note on the whole of it",
                        act.run(move |app, cx| app.note_on(&item, cx)),
                    )
                    .chord("N"),
                );
            }
            rows.push(MenuRow::rule());
            for tool in [Tool::Look].into_iter().chain(Tool::DRAW) {
                rows.push(
                    // Its letter here is its key on the surface, so it says
                    // no chord besides.
                    MenuRow::new(tool.name(), act.run(move |app, cx| app.set_tool(tool, cx)))
                        .key(tool.key())
                        .checked(self.tool == tool),
                );
            }
        }
        if markable {
            rows.push(MenuRow::rule());
            rows.push(
                MenuRow::new("Fit", act.run(|app, cx| app.fit(cx)))
                    .chord("Z")
                    .checked(self.view.fit),
            );
            rows.push(
                MenuRow::new("Actual size", act.run(|app, cx| app.actual_size(cx))).chord("0"),
            );
            if self.items().len() > 1 {
                rows.push(
                    MenuRow::new("Compare", act.run(|app, cx| app.toggle_side(cx)))
                        .chord("C")
                        .checked(self.view.side),
                );
                let now = self.compare_mode();
                for mode in Compare::ALL {
                    rows.push(
                        MenuRow::new(
                            format!("Compare: {}", mode.name()),
                            act.run(move |app, cx| app.set_compare(mode, cx)),
                        )
                        .checked(self.view.side && now == mode),
                    );
                }
            }
            rows.push(
                MenuRow::new(
                    if self.full {
                        "Back beside the answer"
                    } else {
                        "Alone in the window"
                    },
                    act.run(|app, cx| app.toggle_full(cx)),
                )
                .chord("F11"),
            );
        }
        rows.extend(self.media_rows(item.as_ref()));
        rows
    }

    /// What is done to one mark: write on it, take it away.
    fn one_mark_rows(&self, n: usize, id: &str, fixed: bool, act: &Act) -> Vec<MenuRow> {
        let (write, gone) = (id.to_string(), id.to_string());
        let mut rows = vec![MenuRow::new(
            if fixed {
                format!("Show mark {n}")
            } else {
                format!("Write on mark {n}")
            },
            act.run(move |app, cx| app.open_mark(&write, cx)),
        )];
        if !fixed {
            rows.push(
                MenuRow::new(
                    format!("Remove mark {n}"),
                    act.run(move |app, cx| app.delete_mark(&gone, cx)),
                )
                .chord("Del"),
            );
        }
        rows
    }

    /// Open in the browser and copy the address, for `item`'s media.
    fn media_rows(&self, item: Option<&Item>) -> Vec<MenuRow> {
        let Some(url) = item.and_then(|i| self.page_url(i)) else {
            return vec![];
        };
        let to = url.clone();
        let mut rows = vec![
            MenuRow::rule(),
            MenuRow::new("Open in the browser", move |_, cx| cx.open_url(&to)),
            copy_row("Copy its address", url),
        ];
        // The caption lies over the picture, where a press marks it.
        if let Some(caption) = item
            .map(|i| i.media.caption.trim())
            .filter(|c| !c.is_empty())
        {
            rows.push(copy_row("Copy its caption", caption.to_string()));
        }
        rows
    }

    /// An attached text: the web address under the pointer (as plain text
    /// writes them), the words selected,
    /// and the file.
    fn written_rows(&self, at: Point<Pixels>) -> Vec<MenuRow> {
        let mut rows = vec![];
        let written = self.written.borrow();
        if let Some(url) = written.link_at(at) {
            let to = url.clone();
            rows.push(MenuRow::new("Open link", move |_, cx| cx.open_url(&to)));
            rows.push(copy_row("Copy link", url));
        }
        if let Some(words) = written.copied() {
            rows.push(copy_row("Copy", words).chord("Ctrl C"));
        }
        rows.extend(self.media_rows(self.shown_item().as_ref()));
        rows
    }

    /// The document at character `at`: the passage there chosen (or his
    /// mark there), and the pens for it.
    fn paper_rows(&mut self, at: usize, cx: &mut Context<Self>) -> Vec<MenuRow> {
        let Some(paper) = self.paper() else {
            return vec![];
        };
        // A right click inside what is chosen keeps it: he chose it to
        // mark it.
        let inside = self
            .grading
            .chosen
            .as_ref()
            .is_some_and(|r| r.contains(&at));
        if !inside {
            self.press_text(at, cx);
            self.release_text(cx);
        }
        let Some(r) = self.grading.chosen.clone() else {
            return vec![];
        };
        let act = Act(cx.weak_entity());
        let mut rows = vec![];
        if !self.read_only() {
            for kind in paper::TEXT_MARKS {
                rows.push(
                    MenuRow::new(
                        paper::pen_name(kind),
                        act.run(move |app, cx| app.use_pen(kind, cx)),
                    )
                    .chord(paper::pen_key(kind)),
                );
            }
            if self.grading.mark.is_some() {
                rows.push(
                    MenuRow::new("Remove the mark", act.run(|app, cx| app.remove_chosen(cx)))
                        .chord("Del"),
                );
            }
            rows.push(MenuRow::rule());
        }
        rows.push(copy_row("Copy the passage", paper.copy_passage(&r)));
        rows
    }

    /// A page: mark it in Comment mode, open it in the browser.
    fn page_rows(&mut self, cx: &mut Context<Self>) -> Vec<MenuRow> {
        let act = Act(cx.weak_entity());
        let item = self.shown_item();
        let mut rows = vec![];
        if !self.read_only() {
            if ahjo_app_kit::web_view::SHOWS_INSIDE {
                rows.push(
                    MenuRow::new(
                        "Comment on an element",
                        act.run(|app, cx| app.set_tool(Tool::Pin, cx)),
                    )
                    .chord("P")
                    .checked(self.page_comment),
                );
                rows.push(
                    MenuRow::new("Browse", act.run(|app, cx| app.set_tool(Tool::Look, cx)))
                        .chord("V")
                        .checked(!self.page_comment),
                );
            }
            rows.push(
                MenuRow::new("Note on the whole page", act.run(|app, cx| app.note(cx))).chord("N"),
            );
        }
        rows.extend(self.media_rows(item.as_ref()));
        rows
    }

    /// A mark in the list of his marks.
    fn mark_rows_menu(&mut self, id: &str, cx: &mut Context<Self>) -> Vec<MenuRow> {
        let Some((n, m)) = self.numbered().into_iter().find(|(_, m)| m.id == id) else {
            return vec![];
        };
        let act = Act(cx.weak_entity());
        let mut rows = self.one_mark_rows(n, &m.id, self.read_only(), &act);
        if !m.text.trim().is_empty() {
            rows.push(MenuRow::rule());
            rows.push(copy_row("Copy its words", m.text.trim().to_string()));
        }
        rows
    }

    /// An option's card: choose it, look at it, say something on it.
    fn choice_rows(
        &mut self,
        question: Option<usize>,
        option: usize,
        cx: &mut Context<Self>,
    ) -> Vec<MenuRow> {
        let Some(ask) = self.current_ask().cloned() else {
            return vec![];
        };
        let (options, picked) = match (ask.form(), question) {
            (Form::Grill, Some(q)) => {
                let Some(qu) = ask.questions.get(q) else {
                    return vec![];
                };
                let said = self.said(qu);
                (qu.options.clone(), said.pick == Some(option))
            }
            _ => (ask.options.clone(), self.draft().pick == Some(option)),
        };
        let Some(o) = options.get(option) else {
            return vec![];
        };
        let act = Act(cx.weak_entity());
        let mut rows = vec![];
        if !self.read_only() {
            rows.push(MenuRow::new(
                if picked { "Choose none" } else { "Choose this" },
                act.run(move |app, cx| {
                    if question.is_some() {
                        app.goto_question(question, cx);
                    }
                    app.pick(option, cx);
                }),
            ));
        }
        let items = self.items();
        if let Some(i) = items.iter().position(|it| it.option == Some(option)) {
            let what = match items[i].kind() {
                Some(MediaKind::Text) => "Show its document",
                _ => "Show its picture",
            };
            rows.push(MenuRow::new(
                what,
                act.run(move |app, cx| app.show_item(i, cx)),
            ));
            if items[i].takes_notes() && !self.read_only() {
                rows.push(MenuRow::new(
                    "Note on its picture",
                    act.run(move |app, cx| {
                        app.show_item(i, cx);
                        app.note(cx);
                    }),
                ));
            }
        }
        rows.push(MenuRow::rule());
        rows.push(copy_row("Copy its name", o.name.clone()));
        if !o.why.trim().is_empty() {
            rows.push(copy_row("Copy its reason", o.why.trim().to_string()));
        }
        rows
    }

    /// An item in the film strip.
    fn item_rows(&mut self, i: usize, cx: &mut Context<Self>) -> Vec<MenuRow> {
        let items = self.items();
        let Some(item) = items.get(i).cloned() else {
            return vec![];
        };
        let act = Act(cx.weak_entity());
        let mut rows = vec![MenuRow::new(
            "Show it",
            act.run(move |app, cx| app.show_item(i, cx)),
        )];
        if item.takes_notes() && !self.read_only() {
            rows.push(MenuRow::new(
                "Note on the whole of it",
                act.run(move |app, cx| {
                    app.show_item(i, cx);
                    app.note(cx);
                }),
            ));
        }
        if items.len() > 1 && item.compares() {
            rows.push(
                MenuRow::new(
                    "Side by side",
                    act.run(move |app, cx| {
                        app.show_item(i, cx);
                        if !app.view.side {
                            app.toggle_side(cx);
                        }
                    }),
                )
                .chord("C"),
            );
        }
        rows.extend(self.media_rows(Some(&item)));
        rows
    }

    /// An ask in the list.
    fn ask_rows(&mut self, key: Key, cx: &mut Context<Self>) -> Vec<MenuRow> {
        let Some(ask) = self.ask(&key).cloned() else {
            return vec![];
        };
        let act = Act(cx.weak_entity());
        let open = key.clone();
        let web = format!("{}/#{}", self.desks[key.0].place.url, key.1);
        let mut rows = vec![
            MenuRow::new(
                "Open it",
                act.run(move |app, cx| app.open(Some(open.clone()), cx)),
            ),
            MenuRow::new("Open on the web desk", move |_, cx| cx.open_url(&web)),
            MenuRow::rule(),
            copy_row("Copy its id", ask.id.clone()),
            copy_row("Copy its title", ask.title.clone()),
            MenuRow::rule(),
        ];
        if self.stored(&key).is_some() {
            let its = key.clone();
            let drop = act.run(move |app, cx| app.unstore(std::slice::from_ref(&its), cx));
            rows.push(MenuRow::new("Drop the stored answer", drop));
            rows.push(MenuRow::rule());
        }
        rows.extend(self.shown_rows(Some(key.0), cx));
        rows
    }

    /// A tile on the rail: which desks the list shows and in what order,
    /// and the desk on the web.
    fn desk_rows(&mut self, d: Option<usize>, cx: &mut Context<Self>) -> Vec<MenuRow> {
        let mut rows = self.shown_rows(d, cx);
        if let Some(d) = d {
            let (name, web) = (self.desks[d].name(), self.desks[d].place.url.clone());
            rows.push(MenuRow::rule());
            rows.push(MenuRow::new(
                format!("Open {name}'s desk on the web"),
                move |_, cx| cx.open_url(&web),
            ));
        }
        rows
    }

    /// Which desks the list shows, desk `d` alone or every one (when there
    /// are several), and its order.
    fn shown_rows(&mut self, d: Option<usize>, cx: &mut Context<Self>) -> Vec<MenuRow> {
        let act = Act(cx.weak_entity());
        let mut rows = vec![];
        if self.on().nth(1).is_some() {
            if let Some(d) = d {
                let only = act.run(move |app, cx| app.set_only(Some(d), cx));
                // The key is the desk's place on the rail, as its tile says.
                let place = self.on().position(|(i, _)| i == d).filter(|n| *n < 9);
                let row = MenuRow::new(format!("Only {}'s asks", self.desks[d].name()), only)
                    .checked(self.only == Some(d));
                rows.push(match place {
                    Some(n) => row.chord(&format!("Ctrl {}", n + 1)),
                    None => row,
                });
            }
            let every = act.run(|app, cx| app.set_only(None, cx));
            rows.push(
                MenuRow::new("Every desk's asks", every)
                    .checked(self.only.is_none())
                    .chord("Alt 0"),
            );
        }
        let order = self.config.order.label().to_string();
        rows.push(MenuRow::sub("Order", Some(order), self.order_rows(cx)));
        rows
    }

    /// The orders of the list, the one it has checked.
    pub fn order_rows(&self, cx: &mut Context<Self>) -> Vec<MenuRow> {
        let act = Act(cx.weak_entity());
        crate::desk::Order::ALL
            .into_iter()
            .map(|o| {
                MenuRow::new(o.label(), act.run(move |app, cx| app.set_order(o, cx)))
                    .checked(self.config.order == o)
            })
            .collect()
    }

    /// A note pinned at `p` on `media`, open to write beside the pin.
    pub fn note_at(&mut self, media: &str, p: [f64; 2], cx: &mut Context<Self>) {
        if self.read_only() {
            return;
        }
        if let Some((_, player)) = self.player.as_mut()
            && player.playing
        {
            player.pause();
        }
        let at = self.clip_of(media);
        if let Some(mark) = marks::drawn(String::new(), Tool::Pin, media, &[p], at) {
            self.add_mark(mark, cx);
        }
    }

    /// His stamp at `p` on `media`: put down at once, words
    /// left for later (Write on mark).
    pub fn stamp_at(&mut self, media: &str, p: [f64; 2], stamp: Stamp, cx: &mut Context<Self>) {
        if self.read_only() {
            return;
        }
        let at = self.clip_of(media);
        let id = marks::next_id(&self.marks());
        let mark = marks::stamped(id, stamp, media, p, at);
        self.edit_marks(|m| m.push(mark));
        self.tell_page();
        cx.notify();
    }

    /// A mark chosen to write on: where it is shown, its note open there.
    pub fn open_mark(&mut self, id: &str, cx: &mut Context<Self>) {
        self.select_mark(Some(id.to_string()), true, cx);
        if !self.read_only() {
            self.aim(Aim::MarkNote, cx);
        }
    }
}

/// A row's act on the app, through its weak handle.
struct Act(gpui::WeakEntity<DeskApp>);

impl Act {
    fn run(
        &self,
        f: impl Fn(&mut DeskApp, &mut Context<DeskApp>) + 'static,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let me = self.0.clone();
        move |_, cx| {
            let _ = me.update(cx, |app, cx| f(app, cx));
        }
    }
}

/// A row that puts `words` on the clipboard.
fn copy_row(label: &str, words: String) -> MenuRow {
    MenuRow::new(label, move |_, cx| {
        ahjo_app_kit::widgets::select::copy(words.clone(), cx)
    })
}
