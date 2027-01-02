//! Writing on the item in hand, where it stands: a click on one of its
//! texts opens that text in place, its state, type and priority change
//! from a menu on the word, and comments stand under the text with the
//! field for the next one at the foot. What is written lives in
//! [`Drafts`](crate::drafts::Drafts); each place an item shows has fields
//! of its own over it.
use crate::drafts::{About, Fact, Field, State, Target, fact_of};
use crate::store::issue::{RowKey, Status, Tracker, prose, when};
use crate::text::{Comments, Text};
use crate::tokens::*;
use crate::view::Place;
use crate::{Issue, words};
use ahjo_app_kit::hub::now_ms;
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::popup::OpensPopup;
use ahjo_app_kit::theme::{Theme, size};
use ahjo_app_kit::widgets::comment;
use ahjo_app_kit::widgets::field::{self, FieldEvent, TextField};
use ahjo_app_kit::widgets::inline_edit::{InlineEdit, InlineEditEvent};
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::merge::{self, Choice, OnChoice};
use ahjo_app_kit::widgets::{markdown, pane};
use ahjo_issue_contract::commands::{EditIssue, IssueComment, WrittenPart};
use ahjo_issue_contract::{TextPart, Worker};
use gpui::{
    AnyElement, AppContext, ClickEvent, Context, Div, Entity, FocusHandle, FontWeight,
    KeyDownEvent, MouseButton, ScrollHandle, SharedString, Stateful, Window, canvas, div,
    prelude::*, px,
};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// The types a Bead can be given here; one of another type keeps it until
/// one of these is chosen.
const KINDS: [&str; 6] = ["bug", "feature", "task", "chore", "epic", "decision"];
/// The texts that may be empty, and what starts one.
const STARTS: [(TextPart, &str); 4] = [
    (TextPart::Description, "Write a description"),
    (TextPart::Design, "Write a design"),
    (TextPart::Acceptance, "Write acceptance criteria"),
    (TextPart::Notes, "Write notes"),
];
/// The most lines the comment's field grows to before it scrolls.
const COMMENT_LINES: usize = 8;

/// The item a place shows, and the fields it writes in there.
pub(crate) struct InHand {
    reference: String,
    fields: HashMap<Field, Entity<TextField>>,
    /// The title's rename, whose field is among `fields`.
    title: Option<Entity<InlineEdit>>,
    /// The keyboard of each text shown beside somebody else's change to it,
    /// in place of its field.
    both: HashMap<Field, FocusHandle>,
    pub scroll: ScrollHandle,
    /// The comments are to be brought into view at the next draw.
    jump: Rc<Cell<bool>>,
}

impl Issue {
    /// The item a draft on `row` is for; none while its node is not known.
    fn target(&self, row: usize) -> Option<Target> {
        let r = self.board.rows.get(row)?;
        Some(Target {
            reference: r.reference.clone(),
            node: self.node_for_project(r.project)?,
            id: r.written_id(&self.board),
        })
    }
    /// Its texts can be changed: a pull request's stand on GitHub.
    fn takes_edits(&self, row: usize) -> bool {
        self.board.rows[row].pull.is_none()
    }
    /// It has comments, a type and a priority to change: a Bead does.
    pub(crate) fn is_bead(&self, row: usize) -> bool {
        self.board.projects[self.board.rows[row].project].tracker == Tracker::Beads
    }
    pub(crate) fn is_in_hand(&self, reference: &str) -> bool {
        self.in_hand.values().any(|h| h.reference == reference)
    }
    pub(crate) fn scroll_in(&self, place: Place) -> Option<&ScrollHandle> {
        self.in_hand.get(&place).map(|h| &h.scroll)
    }

    /// Makes ready what `place` draws of `row`: its text and comments read,
    /// and a field for each draft and for the next comment.
    pub(crate) fn take_in_hand(
        &mut self,
        row: usize,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.target(row) else {
            return;
        };
        let before = self.in_hand.get(&place).map(|h| h.reference.clone());
        if before.as_ref() != Some(&target.reference) {
            let scroll = match self.in_hand.remove(&place) {
                Some(before) => before.scroll,
                None => ScrollHandle::new(),
            };
            scroll.set_offset(Default::default());
            let hand = InHand {
                reference: target.reference.clone(),
                fields: HashMap::new(),
                title: None,
                both: HashMap::new(),
                scroll,
                jump: Rc::default(),
            };
            self.in_hand.insert(place, hand);
            if let Some(before) = before.filter(|b| !self.is_in_hand(b)) {
                self.drafts
                    .update(cx, |d, cx| d.close_unchanged(&before, cx));
            }
        }
        self.want_text(row, cx);
        self.want_comments(row, cx);
        let mut written: HashMap<Field, String> = HashMap::new();
        let (mut joined, mut clashes) = (HashMap::new(), HashSet::new());
        for draft in self.drafts.read(cx).of(&target.reference) {
            written.insert(draft.field, draft.text.clone());
            if let Some(join) = draft.joined() {
                joined.insert(draft.field, join.clone());
            }
            if matches!(draft.state, State::Clash(_)) {
                clashes.insert(draft.field);
            }
        }
        if self.is_bead(row) {
            written.entry(Field::Comment).or_default();
        }
        let hand = self.in_hand.get_mut(&place).expect("put there above");
        hand.fields.retain(|f, _| written.contains_key(f));
        hand.both.retain(|f, _| clashes.contains(f));
        for (what, text) in written {
            // A field over a draft written in elsewhere follows it.
            if let Some(field) = hand.fields.get(&what) {
                if field.read(cx).text != text {
                    field.update(cx, |f, cx| match joined.get(&what) {
                        Some(join) if join.mine == f.text => {
                            f.replace(&text, join.moved(f.caret_index()), cx)
                        }
                        _ => f.set(&text, false, cx),
                    });
                }
                // Both texts come where the field was, and take its
                // keyboard, or the page's after a press on Save.
                if clashes.contains(&what) && !hand.both.contains_key(&what) {
                    let both = cx.focus_handle();
                    if field.read(cx).is_focused(window) || self.focus.is_focused(window) {
                        window.focus(&both, cx);
                    }
                    hand.both.insert(what, both);
                }
                continue;
            }
            if what == Field::Text(TextPart::Title) {
                let edit = cx.new(|cx| InlineEdit::kept("Title", &text, cx));
                let target = target.clone();
                cx.subscribe(&edit, move |w, _, ev: &InlineEditEvent, cx| match ev {
                    InlineEditEvent::Typed(text) => {
                        w.hold(&target.reference, place, cx);
                        w.drafts
                            .update(cx, |d, cx| d.typed(&target, what, text, cx));
                    }
                    InlineEditEvent::Committed(_) => w.submit(&target.reference, what, false, cx),
                    InlineEditEvent::Reverted => {}
                })
                .detach();
                hand.fields.insert(what, edit.read(cx).field().clone());
                hand.title = Some(edit);
                if clashes.contains(&what) {
                    hand.both.insert(what, cx.focus_handle());
                }
                continue;
            }
            let field = cx.new(|cx| {
                let mut field = match what {
                    Field::Text(_) => TextField::new(cx, "").prose(),
                    Field::Comment => comment::text(comment::Keys::EnterAdds, cx)
                        .min_lines(1)
                        .max_lines(COMMENT_LINES),
                    Field::Finish => TextField::new(cx, "Why (optional)")
                        .multiline()
                        .min_lines(1)
                        .max_lines(COMMENT_LINES),
                };
                field.set(&text, false, cx);
                field
            });
            let target = target.clone();
            cx.subscribe_in(&field, window, move |w, field, ev, _, cx| {
                w.field_event(&target, what, place, field, *ev, cx)
            })
            .detach();
            hand.fields.insert(what, field);
            // Come to with both texts already up, the page keeps its keys.
            if clashes.contains(&what) {
                hand.both.insert(what, cx.focus_handle());
            }
        }
    }

    fn field_event(
        &mut self,
        target: &Target,
        what: Field,
        place: Place,
        field: &Entity<TextField>,
        ev: FieldEvent,
        cx: &mut Context<Self>,
    ) {
        match ev {
            FieldEvent::Changed => {
                self.hold(&target.reference, place, cx);
                let text = field.read(cx).text.clone();
                self.drafts
                    .update(cx, |d, cx| d.typed(target, what, &text, cx));
            }
            FieldEvent::Submit => self.submit(&target.reference, what, false, cx),
            FieldEvent::SubmitAlt => self.submit(&target.reference, what, true, cx),
            // The comment's field stands outside what scrolls.
            FieldEvent::Moved if what != Field::Comment => {
                if let (Some(caret), Some(scroll)) =
                    (field.read(cx).caret(), self.scroll_in(place).cloned())
                {
                    pane::reveal(&scroll, caret, cx);
                }
            }
            _ => {}
        }
    }

    /// The page stays on the item written on: shown only as the list's
    /// first, another could take its place under the hand.
    fn hold(&mut self, reference: &str, place: Place, cx: &mut Context<Self>) {
        if place == Place::Page
            && self.selected_row().is_none()
            && let Some(row) = self.board.find(reference)
        {
            self.select(row, cx);
        }
    }

    /// Saves what a field holds; `tell` gives a comment to the session on
    /// the item too, where there is one.
    fn submit(&mut self, reference: &str, what: Field, tell: bool, cx: &mut Context<Self>) {
        let row = self.board.find(reference);
        match what {
            Field::Text(part) => self.drafts.update(cx, |d, cx| d.save(reference, part, cx)),
            Field::Comment => {
                let tell = row.filter(|_| tell).and_then(|row| {
                    let about = format!("My comment on {}:", self.line_of(row));
                    Some((self.session_on(row)?, about))
                });
                self.drafts
                    .update(cx, |d, cx| d.comment(reference, tell, cx));
            }
            Field::Finish => {
                if let Some(row) = row {
                    let was = fact_of(&self.board.rows[row], Fact::State);
                    self.drafts.update(cx, |d, cx| d.finish(reference, was, cx));
                }
            }
        }
    }

    /// The session a comment on `row` is worth telling, of those that run an
    /// agent: its lead when that is not on another item, else the one on it
    /// that said something last.
    pub(crate) fn session_on(&self, row: usize) -> Option<String> {
        let r = &self.board.rows[row];
        let node = self.node_for_project(r.project)?;
        let live = self.live.get(&node)?;
        let sessions = live.live.sessions.as_deref()?;
        let agents = || sessions.iter().filter(|s| live.agents.contains(&s.name));
        let on = |s: &&Worker| {
            s.issue
                .as_deref()
                .is_some_and(|i| i == r.reference || i == r.id)
        };
        let named = crate::on_it::named(r);
        agents()
            .find(|s| named.as_ref() == Some(&s.name) && (s.issue.is_none() || on(s)))
            .or_else(|| agents().filter(on).max_by_key(|s| s.last_output))
            .map(|s| s.name.clone())
    }

    /// Opens a field over a text that says `was`, its caret before the byte
    /// `at`.
    #[allow(clippy::too_many_arguments)]
    fn write(
        &mut self,
        key: &RowKey,
        what: Field,
        was: &str,
        at: Option<usize>,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.row_of(key, cx) else {
            return;
        };
        let Some(target) = self.target(row) else {
            return;
        };
        self.hold(&target.reference, place, cx);
        self.drafts
            .update(cx, |d, cx| d.open(&target, what, was, cx));
        self.take_in_hand(row, place, window, cx);
        self.prose.borrow_mut().clear();
        let field = self
            .in_hand
            .get(&place)
            .and_then(|h| h.fields.get(&what))
            .cloned();
        if let Some(field) = field {
            field::focus(&field, window, cx);
            if let Some(at) = at {
                field.update(cx, |f, cx| f.caret_to(at, cx));
            }
        }
        cx.notify();
    }

    /// The keyboard goes to the field over `what`.
    fn focus_field(&self, what: Field, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.in_hand.get(&place).and_then(|h| h.fields.get(&what));
        if let Some(field) = field.cloned() {
            field::focus(&field, window, cx);
        }
    }

    /// Escape in a field: the keyboard goes back to the item. What is
    /// written stays; an edit that changed nothing closes.
    fn leave_field(
        &mut self,
        reference: &str,
        what: Field,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Asked whether to discard, Escape says no.
        let asked = self.drafts.read(cx).get(reference, what);
        if asked.is_some_and(|d| d.asks_discard) {
            self.drafts
                .update(cx, |d, cx| d.keep_editing(reference, what, cx));
            return;
        }
        self.drafts
            .update(cx, |d, cx| d.close_unchanged(reference, cx));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The field over `what` in `place`, with Escape leaving it.
    fn field_of(&self, what: Field, place: Place, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let hand = self.in_hand.get(&place)?;
        let field = hand.fields.get(&what)?.clone();
        let shown = match (&hand.title, what) {
            (Some(title), Field::Text(TextPart::Title)) => title.clone().into_any_element(),
            _ => field.into_any_element(),
        };
        Some(self.over_field(what, place, cx)?.child(shown))
    }

    /// What a field of `place` stands in: a press in it is its own, and
    /// Escape leaves it.
    fn over_field(
        &self,
        what: Field,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let reference = self.in_hand.get(&place)?.reference.clone();
        let held = reference.clone();
        let name = match what {
            Field::Text(TextPart::Title) => "issue-field-title",
            Field::Text(TextPart::Description) => "issue-field-description",
            Field::Text(TextPart::Design) => "issue-field-design",
            Field::Text(TextPart::Acceptance) => "issue-field-acceptance",
            Field::Text(TextPart::Notes | TextPart::Reason) => "issue-field-notes",
            Field::Comment => "issue-field-comment",
            Field::Finish => "issue-field-finish",
        };
        Some(
            div()
                .id(name)
                .debug_selector(move || name.into())
                .w_full()
                // A press in it is not one on the text around it.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |w, _, _, cx| {
                        cx.stop_propagation();
                        w.hold(&held, place, cx);
                    }),
                )
                .on_key_down(cx.listener(move |w, e: &KeyDownEvent, window, cx| {
                    if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
                        cx.stop_propagation();
                        w.leave_field(&reference, what, window, cx);
                    }
                })),
        )
    }

    /// "Discard your changes?", once Discard was pressed on some.
    fn discard_asked(
        &self,
        t: &Theme,
        reference: &str,
        field: Field,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let draft = self.drafts.read(cx).get(reference, field)?;
        if !draft.asks_discard {
            return None;
        }
        let (discard, keep) = (reference.to_owned(), reference.to_owned());
        Some(pane::asks(
            t,
            "Discard your changes?",
            [
                kit::button(t, "issue-confirm-discard", "Discard", Kind::Primary)
                    .debug_selector(|| "issue-confirm-discard".into())
                    .on_click(cx.listener(move |w, _, _, cx| {
                        w.drafts.update(cx, |d, cx| d.discard(&discard, field, cx))
                    }))
                    .into_any_element(),
                pane::act(t, "issue-keep-editing", "Keep editing")
                    .debug_selector(|| "issue-keep-editing".into())
                    .on_click(cx.listener(move |w, _, window, cx| {
                        w.drafts
                            .update(cx, |d, cx| d.keep_editing(&keep, field, cx));
                        w.focus_field(field, place, window, cx);
                    }))
                    .into_any_element(),
            ],
        ))
    }

    /// Discard and Save for an edited text, or that it is being saved.
    fn save_acts(
        &self,
        t: &Theme,
        reference: &str,
        part: TextPart,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Div {
        let acts = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(size::HEAD_GAP));
        let field = Field::Text(part);
        let state = self
            .drafts
            .read(cx)
            .get(reference, field)
            .map(|d| d.state.clone());
        if state == Some(State::Saving) {
            return acts.child(pane::meta(t, "Saving…", None));
        }
        // The two texts are chosen between above the field.
        if matches!(state, Some(State::Clash(_))) {
            return acts;
        }
        let (discard, save) = (reference.to_owned(), reference.to_owned());
        acts.child(
            kit::button(t, "issue-discard", "Discard", Kind::Quiet)
                .debug_selector(|| "issue-discard".into())
                .on_click(cx.listener(move |w, _, window, cx| {
                    w.drafts
                        .update(cx, |d, cx| d.ask_discard(&discard, field, cx));
                    w.focus_field(field, place, window, cx);
                })),
        )
        .child(
            kit::button(t, "issue-save", "Save", Kind::Primary)
                .debug_selector(|| "issue-save".into())
                .tooltip(kit::tip(if part == TextPart::Title {
                    "Enter"
                } else {
                    "Ctrl+Enter"
                }))
                .on_click(cx.listener(move |w, _, _, cx| w.submit(&save, field, false, cx))),
        )
    }

    /// The title in the item's head: a click on it opens it there.
    pub(crate) fn title_part(
        &self,
        t: &Theme,
        row: usize,
        place: Place,
        cx: &mut Context<Self>,
    ) -> (AnyElement, bool) {
        let r = &self.board.rows[row];
        let what = Field::Text(TextPart::Title);
        let open = self.drafts.read(cx).get(&r.reference, what).is_some();
        if let Some(field) = self.field_of(what, place, cx).filter(|_| open) {
            let line = div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(size::HEAD_GAP))
                .child(field.flex_1().min_w_0())
                .child(self.save_acts(t, &r.reference, TextPart::Title, place, cx));
            return (line.into_any_element(), true);
        }
        let title = self
            .drafts
            .read(cx)
            .text(&r.reference, TextPart::Title, &r.title);
        let selector = format!("issue-card-title-{title}");
        let shown = pane::title(t, title.clone()).debug_selector(move || selector);
        if !self.takes_edits(row) {
            return (shown.into_any_element(), false);
        }
        let key = RowKey::of(r);
        let shown = shown.id("issue-title").cursor_text().on_click(cx.listener(
            move |w, e: &ClickEvent, window, cx| {
                if !dragged(e) {
                    w.write(&key, what, &title, None, place, window, cx);
                }
            },
        ));
        (shown.into_any_element(), false)
    }

    /// What the item's menu offers to write.
    pub(crate) fn writing_rows(
        &self,
        key: &RowKey,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Vec<MenuRow> {
        let Some(row) = self.board.position(key).filter(|r| self.takes_edits(*r)) else {
            return Vec::new();
        };
        let r = &self.board.rows[row];
        let drafts = self.drafts.read(cx);
        let title = drafts.text(&r.reference, TextPart::Title, &r.title);
        let mut starts = vec![(TextPart::Title, "Edit the title", title)];
        if let Text::Read(whole, parts) = self.text_of(row)
            && (!parts.is_empty() || whole.trim().is_empty())
        {
            for (part, words) in STARTS {
                let empty = self.part_text(row, part, &parts, cx).trim().is_empty();
                if empty && (part == TextPart::Description || self.is_bead(row)) {
                    starts.push((part, words, String::new()));
                }
            }
        }
        let me = cx.weak_entity();
        starts
            .into_iter()
            .map(|(part, words, was)| {
                let (me, key) = (me.clone(), key.clone());
                MenuRow::new(words, move |window, cx| {
                    let _ = me.update(cx, |w, cx| {
                        w.write(&key, Field::Text(part), &was, None, place, window, cx)
                    });
                })
            })
            .collect()
    }

    /// One of the item's texts as it stands now.
    fn part_text(
        &self,
        row: usize,
        part: TextPart,
        parts: &[WrittenPart],
        cx: &gpui::App,
    ) -> String {
        let read = parts
            .iter()
            .find(|p| p.part == part)
            .map_or("", |p| p.text.as_str());
        self.drafts
            .read(cx)
            .text(&self.board.rows[row].reference, part, read)
    }

    /// The item's texts, each opening in place, then what is missing.
    pub(crate) fn texts_part(
        &self,
        t: &Theme,
        row: usize,
        parts: &[WrittenPart],
        look: &markdown::Look,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Div {
        let r = &self.board.rows[row];
        let mut column = div()
            .debug_selector(|| "issue-text".into())
            .flex()
            .flex_col()
            .gap(px(SPACE_XL));
        let mut any = false;
        for part in [
            TextPart::Description,
            TextPart::Design,
            TextPart::Acceptance,
            TextPart::Notes,
            TextPart::Reason,
        ] {
            let what = Field::Text(part);
            let text = self.part_text(row, part, parts, cx);
            let heading = part.heading().map(|h| format!("## {h}\n\n"));
            if self.drafts.read(cx).get(&r.reference, what).is_some() {
                any = true;
                let title = heading
                    .map(|h| markdown::render_part(look, part_id(part), &markdown::parse(&h)));
                column = column
                    .children(title)
                    .child(self.open_text(t, row, part, place, cx));
                continue;
            }
            if text.trim().is_empty() {
                continue;
            }
            any = true;
            let linked = prose::link_ids(text.trim(), &|id| {
                self.board.find_from(id, r.project).is_some()
            });
            let blocks = markdown::parse(&format!("{}{linked}", heading.unwrap_or_default()));
            let drawn = markdown::render_part(look, part_id(part), &blocks);
            // Why it closed is written by finishing it.
            if part == TextPart::Reason {
                column = column.child(drawn);
                continue;
            }
            let key = RowKey::of(r);
            let id = format!("issue-part-{}", part_id(part));
            let selector = id.clone();
            column = column.child(
                div()
                    .id(SharedString::from(id))
                    .debug_selector(move || selector)
                    .cursor_text()
                    .child(drawn)
                    .on_click(cx.listener(move |w, e: &ClickEvent, window, cx| {
                        if w.followed.take() || w.prose.borrow().claims(e.position()) {
                            return;
                        }
                        let at = w
                            .prose
                            .borrow()
                            .spot_at(e.position())
                            .map(|(shown, at)| place_in(&text, &shown, at));
                        w.write(&key, what, &text, at, place, window, cx);
                    })),
            );
        }
        if !any {
            let key = RowKey::of(r);
            column = column.child(
                div()
                    .id("issue-no-text")
                    .debug_selector(|| "issue-no-text".into())
                    .text_color(t.dim)
                    .cursor_text()
                    .child("No description.")
                    .on_click(cx.listener(move |w, _, window, cx| {
                        let what = Field::Text(TextPart::Description);
                        w.write(&key, what, "", None, place, window, cx);
                    })),
            );
        }
        column
    }

    /// A text being edited: the field and its acts, or, when somebody else
    /// changed it meanwhile, both texts to choose from.
    fn open_text(
        &self,
        t: &Theme,
        row: usize,
        part: TextPart,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Div {
        let reference = &self.board.rows[row].reference;
        let field = Field::Text(part);
        if let Some(both) = self.both_texts(t, reference, part, place, cx) {
            return both;
        }
        let acts = self
            .discard_asked(t, reference, field, place, cx)
            .unwrap_or_else(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(size::HEAD_GAP))
                    .children(self.said_of(t, reference, field, cx))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .child(self.save_acts(t, reference, part, place, cx)),
                    )
            });
        div()
            .flex()
            .flex_col()
            .gap(px(size::HEAD_GAP))
            .children(self.field_of(field, place, cx))
            .child(acts)
    }

    /// Why a draft's last save did not arrive, on a line of its own over its
    /// acts.
    fn said_of(&self, t: &Theme, reference: &str, field: Field, cx: &gpui::App) -> Option<Div> {
        let said = self.drafts.read(cx).get(reference, field)?.said.clone()?;
        let about = match field {
            Field::Finish => About::Fact(Fact::State),
            field => About::Write(field),
        };
        let seen = self.said_in_view(reference, about);
        Some(comment::said(t, "issue-not-saved", said, seen))
    }

    /// Why something failed is read where it was done, so the status line
    /// need not say it too, over the buttons that try again.
    fn said_in_view(
        &self,
        reference: &str,
        about: About,
    ) -> impl Fn(&mut Window, &mut gpui::App) + use<> {
        let (drafts, reference) = (self.drafts.clone(), reference.to_owned());
        move |_, cx| {
            if drafts.read(cx).is_reported(&reference, about) {
                let (drafts, reference) = (drafts.clone(), reference.clone());
                cx.defer(move |cx| drafts.update(cx, |d, cx| d.withdraw(&reference, about, cx)));
            }
        }
    }

    /// Somebody else changed the text under the edit: both, as Files shows
    /// a file that changed on disk.
    fn both_texts(
        &self,
        t: &Theme,
        reference: &str,
        part: TextPart,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let draft = self.drafts.read(cx).get(reference, Field::Text(part))?;
        let State::Clash(merge) = &draft.state else {
            return None;
        };
        let on = self.on_both(reference, part, place, cx);
        let keys = on.clone();
        let line = pane::asks(
            t,
            merge.says(""),
            merge::choices(t, merge.is_settled(), None, true, &on),
        );
        Some(
            div()
                .debug_selector(|| "issue-both".into())
                .when_some(
                    self.in_hand
                        .get(&place)
                        .and_then(|h| h.both.get(&Field::Text(part))),
                    |d, both| d.track_focus(both),
                )
                .on_key_down(move |e: &KeyDownEvent, window, cx| {
                    let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
                    let choice = match key {
                        "escape" if !m.modified() => Choice::KeepEditing,
                        "enter" | "s" if m.control && !m.alt && !m.shift => Choice::SaveBoth,
                        _ => return,
                    };
                    cx.stop_propagation();
                    keys(choice, window, cx);
                })
                .flex()
                .flex_col()
                .gap(px(size::HEAD_GAP))
                .child(line)
                .child(merge::prose(
                    SharedString::from(format!("issue-both-{}", part_id(part))),
                    merge,
                    "",
                    &on,
                )),
        )
    }

    /// What a choice between both texts does; the keyboard goes back to the
    /// field wherever the field comes back.
    fn on_both(
        &self,
        reference: &str,
        part: TextPart,
        place: Place,
        cx: &Context<Self>,
    ) -> OnChoice {
        let (me, reference) = (cx.weak_entity(), reference.to_owned());
        Rc::new(move |choice, window, cx| {
            let _ = me.update(cx, |w, cx| {
                w.drafts.update(cx, |d, cx| match choice {
                    Choice::Pick(piece, side) => d.pick(&reference, part, piece, side, cx),
                    Choice::SaveBoth => d.save_both(&reference, part, cx),
                    Choice::Overwrite => d.overwrite(&reference, part, cx),
                    Choice::KeepEditing => d.keep_editing(&reference, Field::Text(part), cx),
                });
                let clashes = w
                    .drafts
                    .read(cx)
                    .get(&reference, Field::Text(part))
                    .is_some_and(|d| matches!(d.state, State::Clash(_)));
                if !clashes {
                    w.focus_field(Field::Text(part), place, window, cx);
                }
                cx.notify();
            });
        })
    }

    /// What stands over the item's text while its title is not saved, or
    /// it is being finished.
    pub(crate) fn over_text(
        &self,
        t: &Theme,
        row: usize,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let reference = &self.board.rows[row].reference;
        let title = Field::Text(TextPart::Title);
        let mut over = Vec::new();
        over.extend(self.both_texts(t, reference, TextPart::Title, place, cx));
        over.extend(self.discard_asked(t, reference, title, place, cx));
        let drafts = self.drafts.read(cx);
        over.extend(self.said_of(t, reference, title, cx));
        if let Some(finish) = drafts.get(reference, Field::Finish).cloned() {
            let asked = self.discard_asked(t, reference, Field::Finish, place, cx);
            let acts = div().flex_none().flex().gap(px(size::HEAD_GAP));
            let acts = if finish.state == State::Saving {
                acts.child(pane::meta(t, "Finishing…", None))
            } else {
                let (discard, close) = (reference.clone(), reference.clone());
                acts.child(
                    kit::button(t, "issue-finish-discard", "Discard", Kind::Quiet)
                        .debug_selector(|| "issue-finish-discard".into())
                        .on_click(cx.listener(move |w, _, window, cx| {
                            w.drafts
                                .update(cx, |d, cx| d.ask_discard(&discard, Field::Finish, cx));
                            w.focus_field(Field::Finish, place, window, cx);
                        })),
                )
                .child(
                    kit::button(t, "issue-finish", "Finish", Kind::Primary)
                        .debug_selector(|| "issue-finish".into())
                        .tooltip(kit::tip("Enter"))
                        .on_click(cx.listener(move |w, _, _, cx| {
                            w.submit(&close, Field::Finish, false, cx)
                        })),
                )
            };
            over.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(size::HEAD_GAP))
                    .children(self.field_of(Field::Finish, place, cx))
                    .child(asked.unwrap_or_else(|| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(size::HEAD_GAP))
                            .children(self.said_of(t, reference, Field::Finish, cx))
                            .child(div().flex().justify_end().child(acts))
                    })),
            );
        }
        over
    }

    /// A word of the item's that opens a menu to change it, and what stands
    /// in its place while a change is on its way.
    pub(crate) fn fact_word(
        &self,
        word: Stateful<Div>,
        row: usize,
        fact: Fact,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if !self.takes_edits(row) || (fact != Fact::State && !self.is_bead(row)) {
            return word;
        }
        let key = RowKey::of(&self.board.rows[row]);
        word.cursor_pointer().hover(|d| d.underline()).on_popup(
            MouseButton::Left,
            self.host
                .menu_from(cx.entity().downgrade(), move |w, _, cx| {
                    w.fact_rows(&key, fact, place, cx)
                }),
        )
    }

    pub(crate) fn changing(&self, row: usize, fact: Fact, cx: &gpui::App) -> Option<String> {
        let r = &self.board.rows[row];
        self.drafts
            .read(cx)
            .fact(&r.reference, fact, &fact_of(r, fact))
            .map(str::to_owned)
    }

    fn fact_rows(
        &mut self,
        key: &RowKey,
        fact: Fact,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Vec<MenuRow> {
        let Some(row) = self.row_of(key, cx) else {
            return Vec::new();
        };
        let r = &self.board.rows[row];
        let me = cx.weak_entity();
        let set = |words: String, now: String, edit: fn(&mut EditIssue, &str), value: String| {
            let (me, key) = (me.clone(), key.clone());
            MenuRow::new(words, move |_, cx| {
                let mut change = EditIssue::default();
                edit(&mut change, &value);
                let _ = me.update(cx, |w, cx| w.change(&key, fact, now.clone(), change, cx));
            })
        };
        let status = |edit: &mut EditIssue, to: &str| edit.status = Some(to.into());
        match fact {
            Fact::State if r.status == Status::Closed => {
                vec![set(
                    "Reopen".into(),
                    "Reopening…".into(),
                    status,
                    "open".into(),
                )]
            }
            Fact::State if !self.is_bead(row) => {
                vec![set(
                    "Close".into(),
                    "Closing…".into(),
                    status,
                    "closed".into(),
                )]
            }
            Fact::State => {
                let (finish, me) = (key.clone(), me.clone());
                let mut rows = vec![MenuRow::new("Finish…", move |window, cx| {
                    let _ = me.update(cx, |w, cx| {
                        w.write(&finish, Field::Finish, "", None, place, window, cx)
                    });
                })];
                if r.status != Status::Deferred {
                    let row = set(
                        "Put off".into(),
                        "Putting off…".into(),
                        status,
                        "deferred".into(),
                    );
                    rows.push(row.hint(words::stand_means(ahjo_issue_contract::Stand::PutOff)));
                }
                if r.status != Status::Open {
                    let row = set(
                        "Put back".into(),
                        "Putting back…".into(),
                        status,
                        "open".into(),
                    );
                    rows.push(row.hint("Open again, for someone to pick up"));
                }
                rows
            }
            Fact::Kind => KINDS
                .into_iter()
                .map(|kind| {
                    let word = words::capital(&words::kind(kind).0);
                    let edit = |edit: &mut EditIssue, to: &str| edit.kind = Some(to.into());
                    set(word.clone(), word, edit, kind.into()).checked(r.kind == kind)
                })
                .collect(),
            Fact::Priority => (0..=4u8)
                .map(|p| {
                    let word = words::capital(words::priority(p).0);
                    let edit = |edit: &mut EditIssue, to: &str| edit.priority = to.parse().ok();
                    set(
                        word.clone(),
                        format!("{word} priority"),
                        edit,
                        p.to_string(),
                    )
                    .checked(r.priority == Some(p))
                })
                .collect(),
        }
    }

    pub(crate) fn change(
        &mut self,
        key: &RowKey,
        fact: Fact,
        now: String,
        mut edit: EditIssue,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.row_of(key, cx) else {
            return;
        };
        let r = &self.board.rows[row];
        let same = edit.kind.as_ref() == Some(&r.kind)
            || (edit.priority.is_some() && edit.priority == r.priority);
        let Some(target) = self.target(row).filter(|_| !same) else {
            return;
        };
        edit.reference = target.reference.clone();
        let was = fact_of(r, fact);
        self.drafts
            .update(cx, |d, cx| d.change(&target, fact, was, now, edit, cx));
    }

    /// How many comments the item has, as a way down to them.
    pub(crate) fn comments_link(
        &self,
        t: &Theme,
        row: usize,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let count = match self.comments_of(row)? {
            Comments::Read(all) => all.len(),
            Comments::Reading(..) | Comments::Failed(..) => self.board.rows[row].comments as usize,
        };
        let words = match count {
            0 => return None,
            1 => "1 comment".to_string(),
            n => format!("{n} comments"),
        };
        Some(
            kit::link(t, "issue-to-comments", words, t.accent)
                .debug_selector(|| "issue-to-comments".into())
                .on_click(cx.listener(move |w, _, _, cx| {
                    if let Some(hand) = w.in_hand.get(&place) {
                        hand.jump.set(true);
                    }
                    cx.notify();
                })),
        )
    }

    /// The item's comments, oldest first.
    pub(crate) fn comments_part(
        &self,
        t: &Theme,
        row: usize,
        look: &markdown::Look,
        place: Place,
    ) -> Option<Div> {
        let (comments, note): (&[IssueComment], _) = match self.comments_of(row)? {
            Comments::Read(all) if all.is_empty() => return None,
            Comments::Read(all) => (all, None),
            Comments::Reading(older, _) => (
                older,
                older.is_empty().then(|| "Reading the comments…".into()),
            ),
            Comments::Failed(older, why) => {
                (older, Some(format!("Could not read the comments: {why}")))
            }
        };
        let project = self.board.rows[row].project;
        let hand = self.in_hand.get(&place)?;
        let (scroll, jump) = (hand.scroll.clone(), hand.jump.clone());
        let marker = canvas(
            move |bounds, window, cx| {
                if jump.take() {
                    let scroll = scroll.clone();
                    window.defer(cx, move |window, cx| {
                        pane::reveal(&scroll, bounds, cx);
                        window.refresh();
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        let mut column = pane::section(t, "Comments")
            .debug_selector(|| "issue-comments".into())
            .relative()
            .gap(px(SPACE_XL))
            .child(marker);
        for (i, comment) in comments.iter().enumerate() {
            let age = when::parse(&comment.created)
                .map(|at| format!("{} ago", when::age(at, now_ms())))
                .unwrap_or_default();
            let text = prose::link_ids(comment.text.trim(), &|id| {
                self.board.find_from(id, project).is_some()
            });
            let id = format!("issue-comment-{i}");
            let selector = id.clone();
            column = column.child(
                div()
                    .debug_selector(move || selector)
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_XS))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_baseline()
                            .gap(px(size::HEAD_GAP))
                            .child(
                                // An agent signs `<session> · <harness> · …`.
                                div()
                                    .id(SharedString::from(format!("issue-comment-by-{i}")))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(
                                        comment
                                            .author
                                            .split(" · ")
                                            .next()
                                            .unwrap_or_default()
                                            .to_owned(),
                                    )
                                    .tooltip(kit::tip(comment.author.clone())),
                            )
                            .child(pane::meta(t, age, None)),
                    )
                    .child(markdown::render_part(
                        look,
                        &id,
                        &markdown::parse_comment(&text),
                    )),
            );
        }
        Some(column.children(note.map(|n| div().text_color(t.dim).child(n))))
    }

    /// The field for the next comment, under what scrolls.
    pub(crate) fn comment_foot(
        &self,
        t: &Theme,
        row: usize,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !self.is_bead(row) {
            return None;
        }
        let reference = self.board.rows[row].reference.clone();
        let field = self.in_hand.get(&place)?.fields.get(&Field::Comment)?;
        let field = comment::comment("issue-comment-text", field, comment::Keys::EnterAdds);
        let drafts = self.drafts.read(cx);
        let draft = drafts.get(&reference, Field::Comment).cloned();
        let untold = drafts.untold(&reference).cloned();
        let mut foot = div()
            .debug_selector(|| "issue-comment-foot".into())
            .flex_none()
            .w_full()
            .border_t_1()
            .border_color(t.divider)
            .px(px(size::PAD))
            .py(px(size::HEAD_GAP))
            .flex()
            .flex_col()
            .gap(px(size::HEAD_GAP));
        if let Some(untold) = untold {
            let (again, leave) = (reference.clone(), reference.clone());
            let (send, id) = match untold.may_be_there {
                true => ("Send a second time", "issue-tell-twice"),
                false => (comment::SEND_AGAIN, "issue-tell-again"),
            };
            let session = untold.session.clone();
            let node = Some(untold.target.node.clone());
            // What to do first, where it may be there already.
            let open = untold.may_be_there.then(|| {
                kit::button(t, "issue-untold-open", "Open session", Kind::Primary)
                    .debug_selector(|| "issue-untold-open".into())
                    .on_click(cx.listener(move |w, _, _, cx| {
                        w.reveal_live("session", &session, node.clone(), true, cx)
                    }))
            });
            foot = foot.child(
                div()
                    .debug_selector(|| "issue-untold".into())
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(size::HEAD_GAP))
                    .child(comment::said(
                        t,
                        "issue-untold-said",
                        untold.why.clone(),
                        self.said_in_view(&reference, About::Told),
                    ))
                    .child(
                        kit::button(t, "issue-untold-leave", comment::DISCARD, Kind::Quiet)
                            .debug_selector(|| "issue-untold-leave".into())
                            .on_click(cx.listener(move |w, _, _, cx| {
                                w.drafts.update(cx, |d, cx| d.leave_untold(&leave, cx))
                            })),
                    )
                    .child(
                        kit::button(t, id, send, Kind::Plain)
                            .debug_selector(move || id.into())
                            .tooltip(kit::tip(format!("To {}", untold.session)))
                            .on_click(cx.listener(move |w, _, _, cx| {
                                w.drafts.update(cx, |d, cx| d.tell_again(&again, cx))
                            })),
                    )
                    .children(open),
            );
        }
        let add = |tell: bool| {
            let reference = reference.clone();
            move |w: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                w.submit(&reference, Field::Comment, tell, cx)
            }
        };
        let seen = self.said_in_view(&reference, About::Write(Field::Comment));
        let field = match draft {
            None => field,
            Some(draft) if draft.state == State::Saving => {
                field
                    .saving(true)
                    .add("issue-comment", "Add comment", |_, _, _| {})
            }
            Some(draft) if draft.text.trim().is_empty() => field.said(draft.said, seen),
            Some(draft) if draft.asks_discard => field,
            Some(draft) => {
                let discard = reference.clone();
                let field = field.said(draft.said, seen).discard(
                    "issue-comment-discard",
                    "",
                    cx.listener(move |w, _, window, cx| {
                        w.drafts
                            .update(cx, |d, cx| d.ask_discard(&discard, Field::Comment, cx));
                        w.focus_field(Field::Comment, place, window, cx);
                    }),
                );
                let field = match self.session_on(row) {
                    Some(session) => {
                        field.add_and_send("issue-comment-tell", &session, cx.listener(add(true)))
                    }
                    None => field,
                };
                field.add("issue-comment", "Add comment", cx.listener(add(false)))
            }
        };
        let asked = self.discard_asked(t, &reference, Field::Comment, place, cx);
        let field = self.over_field(Field::Comment, place, cx)?.child(field);
        Some(foot.child(field).children(asked))
    }
}

fn part_id(part: TextPart) -> &'static str {
    match part {
        TextPart::Title => "title",
        TextPart::Description => "description",
        TextPart::Design => "design",
        TextPart::Acceptance => "acceptance",
        TextPart::Notes => "notes",
        TextPart::Reason => "reason",
    }
}

/// The pointer moved between the press and its release: words were
/// selected, not the title pressed.
fn dragged(e: &ClickEvent) -> bool {
    match e {
        ClickEvent::Mouse(e) => {
            let moved = e.up.position - e.down.position;
            moved.x.abs() > px(DRAG) || moved.y.abs() > px(DRAG)
        }
        _ => false,
    }
}

/// Where the byte `at` of a text as `shown` stands in `written`, the
/// Markdown it was drawn from: found by the words there, else by the
/// shown text's first ones, else the start.
fn place_in(written: &str, shown: &str, at: usize) -> usize {
    const WORDS: usize = 12;
    let words = |from: usize| -> &str {
        let rest = &shown[shown.floor_char_boundary(from)..];
        &rest[..rest.floor_char_boundary(WORDS)]
    };
    let start = written.find(words(0)).unwrap_or(0);
    match words(at) {
        "" => start + shown.len().min(written.len() - start),
        here => written[start..].find(here).map_or(start, |n| start + n),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_finds_its_words_in_the_markdown() {
        let written = "Intro.\n\n- One `thing` here\n- **Second** thing there";
        assert_eq!(
            place_in(written, "Second thing there", 7),
            written.find("thing there").unwrap()
        );
        assert_eq!(place_in(written, "Intro.", 0), 0);
        assert_eq!(place_in(written, "Intro.", 6), 6);
        assert_eq!(place_in(written, "not there at all", 3), 0);
        // Counted in bytes, cut between characters.
        assert_eq!(place_in("Älä mene äkkiä pois", "Älä mene äkkiä pois", 6), 6);
    }
}
