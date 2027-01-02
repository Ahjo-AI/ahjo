//! Creating, renaming, copying and deleting a relay: New opens a popup
//! beside the button it came from, Delete asks on its row of the menu,
//! and a rename edits the name where the menu was, in the relay's head or on
//! its row of the list.
use super::*;
use crate::store::navigator::Group;
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::popup::{self, Outside, Popup, PopupId};
use ahjo_app_kit::theme::Theme;
use ahjo_app_kit::theme::theme;
use ahjo_app_kit::widgets::inline_edit::{InlineEdit, InlineEditEvent};
use ahjo_relays_contract::commands::{RelayCreate, RelayDelete, RelayEdit, RelayEdited};
use gpui::{AnyElement, Focusable, FontWeight, SharedString};

/// What a deleted relay leaves behind, said where Delete is.
const DELETE_KEEPS: &str = "Its node keeps an archive of it, and its runs stay.";

/// New's form, in its popup.
struct Form {
    /// The node the relay is made on.
    node: String,
    name: Entity<TextField>,
    /// What a new relay is for, kept as an annotation on it.
    intent: Entity<TextField>,
    /// A new relay's rough steps, one per line.
    steps: Entity<TextField>,
    /// The example a new relay starts as a copy of; none starts empty.
    example: Option<&'static ahjo_relays_contract::Example>,
    problem: Option<String>,
    busy: bool,
    popup: Option<PopupId>,
}
/// Where a relay's menu is, and so where its name is edited.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Place {
    Head,
    List,
    /// Its heading over its recent runs.
    Runs,
}
/// A relay something is done to, open or not.
#[derive(Clone)]
pub(super) struct Target {
    node: String,
    slug: String,
    title: String,
    /// The revision it was read or listed at: a relay changed since is
    /// refused, not written over.
    rev: Option<i64>,
    /// Its file's version, known once it is read.
    etag: Option<String>,
    broken: Option<String>,
}
impl Target {
    fn is(&self, node: &str, slug: &str) -> bool {
        self.node == node && self.slug == slug
    }
}
/// What a row of a relay's menu does.
type Act = fn(&mut RelaysPage, Target, Place, &mut Window, &mut Context<RelaysPage>);
/// A relay's name as it is edited.
struct Rename {
    node: String,
    slug: String,
    title: String,
    rev: i64,
    etag: Option<String>,
    place: Place,
    edit: Entity<InlineEdit>,
    problem: Option<String>,
    busy: bool,
    _edit: gpui::Subscription,
}
#[derive(Default)]
pub(super) struct Manage {
    form: Option<Form>,
    rename: Option<Rename>,
}
impl RelaysPage {
    pub(super) fn manage_unsaved(&self, cx: &gpui::App) -> Option<String> {
        if let Some(rename) = &self.manage.rename {
            // Another relay's new name is on its way: nothing here waits.
            let is_open = (self.state.selected.as_ref())
                .is_some_and(|(n, s)| *n == rename.node && *s == rename.slug);
            if rename.busy && is_open {
                return Some("Saving relay".into());
            }
            if !rename.busy && rename.edit.read(cx).text(cx) != rename.title {
                return Some("Relay name".into());
            }
        }
        let form = self.manage.form.as_ref()?;
        if form.busy {
            return Some("Saving relay".into());
        }
        if !form.name.read(cx).text.is_empty() {
            return Some("Relay name".into());
        }
        (!(form.intent.read(cx).text.trim().is_empty()
            && form.steps.read(cx).text.trim().is_empty()))
        .then(|| "New relay".into())
    }
    pub(super) fn open_relay_create(
        &mut self,
        at: Spot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.leaves_first_in(window, move |p, window, cx| {
            p.open_relay_create(at, window, cx)
        }) {
            return;
        }
        if self.unsaved(cx).is_some() {
            self.state.error = Some("Save or discard the current draft first.".into());
            cx.notify();
            return;
        }
        let Some(node) = self.host.first(cx).map(|node| node.to_string()) else {
            self.state.error = Some("No node is connected.".into());
            cx.notify();
            return;
        };
        self.open_manage(node, at, window, cx);
    }
    /// What the relay open now is called by a menu, a key or a write.
    fn open_target(&self) -> Option<Target> {
        let (node, slug) = self.state.selected.clone()?;
        let relay = self.state.relay.as_ref()?;
        Some(Target {
            node,
            slug,
            title: relay.title.clone(),
            rev: Some(relay.rev),
            etag: Some(self.state.relay_etag.clone()?),
            broken: None,
        })
    }
    /// A listed relay: the open one as it was read, another as it is listed.
    pub(super) fn listed_target(&self, group: &Group) -> Target {
        self.open_target()
            .filter(|open| open.is(&group.node, &group.slug))
            .unwrap_or_else(|| Target {
                node: group.node.clone(),
                slug: group.slug.clone(),
                title: group.title.clone(),
                rev: group.rev,
                etag: None,
                broken: group.broken.clone(),
            })
    }
    /// What can be done to a relay itself, wherever it is shown: its row in
    /// the list and its head's "…" menu have the same rows and keys. Rename
    /// edits the name in `place`; Delete asks on its row.
    pub(super) fn relay_rows(
        &self,
        relay: Target,
        place: Place,
        cx: &Context<Self>,
    ) -> Vec<MenuRow> {
        let page = cx.weak_entity();
        let with = |act: Act| {
            let (page, relay) = (page.clone(), relay.clone());
            move |window: &mut Window, cx: &mut gpui::App| {
                let relay = relay.clone();
                let _ = page.update(cx, |p, cx| p.on_relay(relay, place, act, window, cx));
            }
        };
        let mut rows = vec![];
        if place != Place::Head {
            rows.push(
                MenuRow::new(
                    "Open",
                    with(|p, r, _, _, cx| p.choose_relay(r.node, r.slug, cx)),
                )
                .key("o"),
            );
        }
        let name = relay.title.clone();
        let mut rename = MenuRow::new(
            "Rename",
            with(|p, r, place, window, cx| p.start_rename(r, place, window, cx)),
        )
        .key("r");
        // F2 is the open relay's.
        if (self.state.selected.as_ref()).is_some_and(|(n, s)| relay.is(n, s)) {
            rename = rename.chord("F2");
        }
        rows.extend([
            rename,
            MenuRow::new("Duplicate", with(|p, r, _, _, cx| p.duplicate(r, cx))).key("d"),
            MenuRow::new("Copy name", move |_, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(name.clone()))
            })
            .key("cp"),
            MenuRow::new("Delete", with(|p, r, _, _, cx| p.delete_relay(r, cx)))
                .hint(DELETE_KEEPS)
                .danger()
                .delete_key(),
        ]);
        if relay.broken.is_some() {
            // Its file has to be put right before Ahjo can write to it.
            for row in &mut rows {
                if ["Rename", "Duplicate", "Delete"].contains(&row.label.as_str()) {
                    *row = MenuRow::new(row.label.clone(), |_, _| {})
                        .refused("Its file cannot be read");
                }
            }
        }
        rows
    }
    /// Does what a relay's menu row does, on the relay as it is once a card
    /// left for that menu is saved.
    fn on_relay(
        &mut self,
        relay: Target,
        place: Place,
        act: Act,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on = relay.clone();
        if self.leaves_first_in(window, move |p, window, cx| {
            p.on_relay(on, place, act, window, cx)
        }) {
            return;
        }
        let relay = self
            .open_target()
            .filter(|open| open.is(&relay.node, &relay.slug))
            .unwrap_or(relay);
        act(self, relay, place, window, cx);
    }
    /// The open relay's rows, for its head's menu.
    pub(super) fn open_relay_rows(&self, cx: &Context<Self>) -> Vec<MenuRow> {
        self.open_target()
            .map(|relay| self.relay_rows(relay, Place::Head, cx))
            .unwrap_or_default()
    }
    /// F2 on the open relay: its name is edited in the head.
    pub(super) fn rename_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(relay) = self.open_target() {
            self.start_rename(relay, Place::Head, window, cx);
        }
    }
    /// The Delete key on the open relay: asks at the head's "…" button.
    pub(super) fn delete_open(&mut self, cx: &mut Context<Self>) {
        let Some(relay) = self.open_target() else {
            return;
        };
        let page = cx.weak_entity();
        self.head_more.clone().when_drawn(
            cx,
            move |spot, _, cx| {
                let _ = page.update(cx, |p, cx| p.ask_delete(relay, spot, cx));
            },
            |_| {},
        );
    }
    fn start_rename(
        &mut self,
        relay: Target,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.unsaved(cx).is_some() {
            self.state.error = Some("Save or discard the current draft first.".into());
            cx.notify();
            return;
        }
        if self.manage.rename.as_ref().is_some_and(|r| r.busy) {
            self.state.error = Some("The last new name is still being saved.".into());
            cx.notify();
            return;
        }
        let Some(rev) = relay.rev else {
            self.state.error = Some("The relay is still loading.".into());
            cx.notify();
            return;
        };
        let edit =
            cx.new(|cx| InlineEdit::new("What it does, such as Write the changelog", window, cx));
        // Enter or a click elsewhere renames it; Esc keeps the name.
        let subscription = cx.subscribe(&edit, |page, _, event, cx| match event {
            InlineEditEvent::Committed(name) => page.submit_rename(name.trim(), cx),
            InlineEditEvent::Reverted => page.end_rename(cx),
            // Told only by an edit kept as a draft.
            InlineEditEvent::Typed(_) => {}
        });
        edit.update(cx, |edit, cx| edit.start(&relay.title, window, cx));
        self.manage.rename = Some(Rename {
            node: relay.node,
            slug: relay.slug,
            title: relay.title,
            rev,
            etag: relay.etag,
            place,
            edit,
            problem: None,
            busy: false,
            _edit: subscription,
        });
        self.state.error = None;
        cx.notify();
    }
    /// A copy of the relay under the next free name, opened.
    fn duplicate(&mut self, relay: Target, cx: &mut Context<Self>) {
        if !self.can_leave(cx) {
            return;
        }
        let asked = self.host.call(
            NodeId(relay.node.clone()),
            RelayCreate {
                slug: String::new(),
                title: None,
                example: None,
                copy_of: Some(relay.slug),
                steps: None,
                about: None,
                updated_by: Some("user".into()),
            },
            cx,
        );
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let _ = this.update(cx, |page, cx| {
                match result {
                    // Gone on to something else meanwhile: the copy is listed.
                    Ok(_) if page.generation != generation || page.unsaved(cx).is_some() => {}
                    Ok(made) => page.open(relay.node, made.created, cx),
                    // A node from before copies refuses the word itself.
                    Err(error) if error.message.contains("copy_of") => {
                        page.state.error =
                            Some("Update the node this relay is on to copy it.".into());
                    }
                    Err(error) => {
                        page.state.error =
                            Some(format!("The relay was not copied: {}", error.message));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    /// Esc, or the rename asked of the node done: the head shows the name.
    fn end_rename(&mut self, cx: &mut Context<Self>) {
        if self.manage.rename.take().is_some() {
            self.resolve_wanted(cx);
            cx.notify();
        }
    }
    /// Escape on the page while the rename stands in the head, its field
    /// not holding the keyboard: the name stays as it was.
    pub(super) fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        if let Some(rename) = self.manage.rename.as_ref().filter(|r| !r.busy) {
            let edit = rename.edit.clone();
            edit.update(cx, |edit, cx| edit.revert(cx));
            self.end_rename(cx);
        }
    }
    /// Renames the relay `title`. Its own name changes nothing; none,
    /// or one the node refuses, keeps the rename open, saying why.
    fn submit_rename(&mut self, title: &str, cx: &mut Context<Self>) {
        let Some(rename) = self.manage.rename.as_mut() else {
            return;
        };
        if title == rename.title {
            self.end_rename(cx);
            return;
        }
        if title.is_empty() {
            rename.problem = Some("A relay needs a name.".into());
            rename.edit.update(cx, |edit, cx| edit.resume(cx));
            cx.notify();
            return;
        }
        rename.busy = true;
        rename.problem = None;
        let previous_title = rename.title.clone();
        let (node, slug, title) = (rename.node.clone(), rename.slug.clone(), title.to_owned());
        let asked = self.host.call(
            NodeId(node.clone()),
            RelayEdit {
                etag: rename.etag.clone(),
                ..edits::board_edit(
                    slug.clone(),
                    vec![rename_patch(&title)],
                    rename.rev,
                    String::new(),
                )
            },
            cx,
        );
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let result: Result<RelayEdited, _> = asked.await;
            let _ = this.update(cx, |page, cx| {
                let is_open = page.generation == generation
                    && page.state.selected.as_ref() == Some(&(node.clone(), slug.clone()));
                let Some(rename) = (page.manage.rename.as_mut())
                    .filter(|r| r.busy && r.node == node && r.slug == slug)
                else {
                    return;
                };
                rename.busy = false;
                match result {
                    Ok(edit) => {
                        let rev = edit.definition.relay.rev;
                        if is_open {
                            page.history.wrote(undo::Version {
                                rev: edit.definition.relay.rev,
                                layout: Some(edit.layout_etag.clone()),
                            });
                            page.history.record(undo::Entry {
                                label: "relay name".into(),
                                steps: vec![undo::Step::board(rename_patch(&previous_title))],
                            });
                            page.state.relay_etag = Some(edit.definition.etag);
                            page.state.relay = Some(edit.definition.relay);
                            page.state.set_layout(edit.layout, edit.layout_etag);
                        }
                        // The list says so now, not once the node lists it.
                        page.state.set_listed_title(&node, &slug, &title, rev);
                        page.end_rename(cx);
                    }
                    Err(error) => {
                        rename.problem = Some(match error.code.as_str() {
                            "unanswered" | "invalid_response" => format!(
                                "{}. The write may have succeeded; check the relay list before retrying.",
                                error.message
                            ),
                            _ => error.message,
                        });
                        rename.edit.update(cx, |edit, cx| edit.resume(cx));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    /// Asks to delete the relay, at `at`: the Delete key's question.
    fn ask_delete(&mut self, relay: Target, at: Spot, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        let title = relay.title.clone();
        let row = MenuRow::new("Delete relay", move |_, cx| {
            let relay = relay.clone();
            let _ = page.update(cx, |p, cx| p.delete_relay(relay, cx));
        })
        .hint(format!("“{title}”: {DELETE_KEEPS}"));
        self.host.confirm(at, row, cx);
    }
    fn delete_relay(&mut self, relay: Target, cx: &mut Context<Self>) {
        let is_open = (self.state.selected.as_ref()).is_some_and(|(n, s)| relay.is(n, s));
        if is_open && self.unsaved(cx).is_some() {
            self.state.error = Some("Save or discard the current draft first.".into());
            cx.notify();
            return;
        }
        let asked = self.host.call(
            NodeId(relay.node.clone()),
            RelayDelete {
                relay: relay.slug.clone(),
                rev: relay.rev,
                etag: relay.etag.clone(),
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let _ = this.update(cx, |page, cx| {
                match result {
                    Ok(_) => {
                        let open = page.state.selected.as_ref();
                        let is_open = open.is_some_and(|(n, s)| relay.is(n, s));
                        if is_open && page.unsaved(cx).is_some() {
                            // Opened and edited while it was being deleted.
                            page.state.error = Some(format!(
                                "“{}” is deleted. Copy what you need from your draft, then discard it.",
                                relay.title
                            ));
                        } else if is_open {
                            page.state.selected = None;
                            page.state.relay = None;
                            page.state.relay_etag = None;
                            page.state.clear_layout();
                            page.comments = None;
                            page.editor = None;
                            page.refused.clear();
                            page.history = undo::History::default();
                            page.reset_run(cx);
                        }
                    }
                    Err(error) => {
                        page.state.error = Some(format!(
                            "“{}” was not deleted: {}",
                            relay.title, error.message
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn open_manage(&mut self, node: String, at: Spot, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| TextField::new(cx, "What it does, such as Write the changelog"));
        let intent = cx.new(|cx| {
            TextField::new(
                cx,
                "As rough as you like: what it makes, for whom, what good looks like",
            )
            .prose()
            .min_lines(4)
        });
        let steps = cx.new(|cx| {
            TextField::new(
                cx,
                "One per line, such as\nGather merged PRs\nDraft\nReview",
            )
            .prose()
            .min_lines(8)
        });
        cx.observe(&name, |_, _, cx| cx.notify()).detach();
        for field in [&name, &intent, &steps] {
            cx.subscribe_in(
                field,
                window,
                |page, field, event: &FieldEvent, window, cx| {
                    let Some(form) = page.manage.form.as_ref() else {
                        return;
                    };
                    // Enter in the name, and Ctrl+Enter anywhere, creates it;
                    // Tab goes to the next field shown, Shift+Tab to the one before.
                    let mut order = vec![form.name.clone(), form.intent.clone()];
                    if form.example.is_none() {
                        order.push(form.steps.clone());
                    }
                    let at = order.iter().position(|f| f == field);
                    match event {
                        FieldEvent::SubmitAlt => page.submit_manage(cx),
                        FieldEvent::Submit if at == Some(0) => page.submit_manage(cx),
                        FieldEvent::Tab => {
                            let next = &order[at.map_or(0, |i| (i + 1) % order.len())];
                            ahjo_app_kit::widgets::field::focus(next, window, cx);
                        }
                        FieldEvent::TabBack => {
                            let before = at.unwrap_or(0) + order.len() - 1;
                            let before = &order[before % order.len()];
                            ahjo_app_kit::widgets::field::focus(before, window, cx);
                        }
                        _ => {}
                    }
                },
            )
            .detach();
        }
        let view = popup::drawn(&cx.entity(), |p: &mut Self, _, cx| p.relay_form(cx), cx);
        let (asked, closed) = (cx.entity().downgrade(), cx.entity().downgrade());
        let popup = self.host.popup(
            Popup::beside(at, view)
                .focus(name.read(cx).focus_handle(cx))
                .outside(Outside::Keep)
                .may_close(move |_, cx| {
                    asked
                        .update(cx, |p, cx| p.manage_may_close(cx))
                        .unwrap_or(true)
                })
                .on_dismiss(move |_, cx| {
                    let _ = closed.update(cx, |p, cx| p.manage_closed(cx));
                }),
            cx,
        );
        self.manage.form = Some(Form {
            node,
            name,
            intent,
            steps,
            example: None,
            problem: None,
            busy: false,
            popup,
        });
        self.state.error = None;
        cx.notify();
    }
    pub(super) fn manage_is_open(&self) -> bool {
        self.manage.form.is_some() || self.manage.rename.is_some()
    }
    /// A rename is open: Escape lets it go.
    pub(super) fn is_renaming(&self) -> bool {
        self.manage.rename.is_some()
    }
    /// Escape or a press outside New's popup: a draft in it stays and
    /// says so, as does a relay being created.
    fn manage_may_close(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(form) = self.manage.form.as_ref() else {
            return true;
        };
        if form.busy {
            return false;
        }
        if self.manage_unsaved(cx).is_some() {
            if let Some(form) = self.manage.form.as_mut() {
                form.problem = Some("Create it, or Cancel to let the draft go.".into());
            }
            cx.notify();
            return false;
        }
        true
    }
    /// New's popup closed.
    fn manage_closed(&mut self, cx: &mut Context<Self>) {
        if self.manage.form.as_ref().is_some_and(|f| f.popup.is_some()) {
            self.manage.form = None;
            self.resolve_wanted(cx);
            cx.notify();
        }
    }
    /// Cancel: the form goes, its popup with it.
    pub(super) fn cancel_manage(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.manage.form.as_ref() else {
            return;
        };
        if form.busy {
            return;
        }
        match form.popup {
            Some(id) => self.host.close_popup(id, cx),
            None => {
                self.manage.form = None;
                self.resolve_wanted(cx);
                cx.notify();
            }
        }
    }
    /// The app follows `node` no more: a form that makes something on it
    /// makes it on the first node instead.
    pub(super) fn manage_leaves(&mut self, node: &NodeId, cx: &gpui::App) {
        if let Some(form) = self.manage.form.as_mut()
            && !form.busy
            && form.node == node.as_str()
            && let Some(first) = self.host.first(cx)
        {
            form.node = first.0;
        }
    }
    /// The form did what it was for: it goes, its popup with it.
    fn end_manage(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.manage.form.take().and_then(|f| f.popup) {
            self.host.close_popup(id, cx);
        }
    }
    fn submit_manage(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.manage.form.as_ref() else {
            return;
        };
        if form.busy {
            return;
        }
        let title = form.name.read(cx).text.trim().to_owned();
        let node = form.node.clone();
        let example = form.example;
        let intent = form.intent.read(cx).text.clone();
        let steps = if example.is_none() {
            form.steps.read(cx).text.clone()
        } else {
            String::new()
        };
        // An example names the relay after itself until it is renamed.
        let title = match example {
            Some(e) if title.is_empty() => e.title.to_owned(),
            _ => title,
        };
        let form = self.manage.form.as_mut().unwrap();
        if title.is_empty() {
            form.problem = Some("A relay needs a name.".into());
            cx.notify();
            return;
        }
        form.busy = true;
        form.problem = None;
        let asked = self.host.call(
            NodeId(node.clone()),
            RelayCreate {
                slug: String::new(),
                title: Some(title),
                example: example.map(|e| e.name.to_owned()),
                copy_of: None,
                about: Some(intent),
                steps: Some(steps),
                updated_by: Some("user".into()),
            },
            cx,
        );
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let _ = this.update(cx, |page, cx| {
                if page.generation != generation { return; }
                let Some(form) = page.manage.form.as_mut() else { return; };
                form.busy = false;
                match result {
                    Ok(created) => {
                        page.end_manage(cx);
                        page.open(node, created.created, cx);
                    }
                    Err(error) if matches!(error.code.as_str(), "unanswered" | "invalid_response") => {
                        form.problem = Some(format!("{}. The write may have succeeded; check the relay list before retrying.", error.message));
                    }
                    Err(error) => form.problem = Some(error.message),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
    fn example_choice(
        &self,
        t: &Theme,
        chosen: Option<&'static ahjo_relays_contract::Example>,
        cx: &mut Context<Self>,
    ) -> Div {
        let row = |id: String,
                   title: &'static str,
                   about: &'static str,
                   on: bool,
                   pick: Option<&'static ahjo_relays_contract::Example>| {
            let selector = id.clone();
            div()
                .id(SharedString::from(id))
                .debug_selector(move || selector.clone())
                .px(px(PAD))
                .py(px(size::RADIUS))
                .rounded(px(size::RADIUS))
                .border_1()
                .border_color(if on { t.accent } else { t.divider })
                .cursor_pointer()
                .hover(|d| d.bg(t.raised))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(
                    div()
                        .text_size(px(size::SMALL))
                        .text_color(t.text2)
                        .child(about),
                )
                .on_click(cx.listener(move |page, _, _, cx| {
                    if let Some(form) = page.manage.form.as_mut() {
                        form.example = pick;
                    }
                    cx.notify();
                }))
        };
        let mut list = div().flex().flex_col().gap(px(size::RADIUS)).child(row(
            "relay-example-empty".into(),
            "Empty",
            "Just what you wrote, or nothing yet.",
            chosen.is_none(),
            None,
        ));
        for e in ahjo_relays_contract::EXAMPLES {
            list = list.child(row(
                format!("relay-example-{}", e.name),
                e.title,
                e.about,
                chosen.is_some_and(|c| c.name == e.name),
                Some(e),
            ));
        }
        list
    }
    /// New's form, in its popup.
    fn relay_form(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = &theme(cx).clone();
        let form = self.manage.form.as_ref()?;
        let mut go = kit::button(
            t,
            "relay-form-submit",
            if form.busy { "Saving…" } else { "Create" },
            Kind::Primary,
        )
        .debug_selector(|| "relay-form-submit".into());
        if !form.busy {
            go = go.on_click(cx.listener(|page, _, _, cx| page.submit_manage(cx)));
        }
        let page = cx.entity().downgrade();
        // A device that is away can make nothing: it shows only while it is
        // the one chosen, so that another can be chosen instead.
        let mut nodes = self.host.followed(cx);
        nodes.retain(|n| n.trouble.is_none() || n.id.as_str() == form.node);
        let nodes = kit::node_choice(
            t,
            "relay-form-node",
            &nodes,
            &form.node,
            move |node, _, cx| {
                let _ = page.update(cx, |page, cx| {
                    if let Some(form) = page.manage.form.as_mut().filter(|form| !form.busy) {
                        form.node = node.to_string();
                        form.problem = None;
                        cx.notify();
                    }
                });
            },
        );
        let fields = div()
            .p(px(PAD))
            .flex()
            .flex_col()
            .gap(px(PAD))
            .child(div().font_weight(FontWeight::SEMIBOLD).child("New relay"))
            .child(pane::meta(
                t,
                "Ctrl+Enter creates it from any field.",
                Some(t.text2),
            ))
            .children(nodes.map(|row| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(PAD))
                    .child(kit::label(t, "Where"))
                    .child(row)
            }))
            .child(kit::label(t, "Name"))
            .child(
                div()
                    .debug_selector(|| "relay-form-name".into())
                    .child(form.name.clone()),
            )
            // Start empty, or from an example that is staffed and
            // wired already.
            // What it is for and its rough steps: a sketch an
            // agent turns into a relay that runs.
            .child(kit::label(t, "What are you making?"))
            .child(
                div()
                    .debug_selector(|| "relay-form-intent".into())
                    .child(form.intent.clone()),
            )
            .when(form.example.is_none(), |d| {
                d.child(kit::label(t, "Rough steps")).child(
                    div()
                        .debug_selector(|| "relay-form-steps".into())
                        .child(form.steps.clone()),
                )
            })
            .child(kit::label(t, "Or start from"))
            .child(self.example_choice(t, form.example, cx))
            .when_some(form.problem.clone(), |d, problem| {
                d.child(
                    div()
                        .debug_selector(|| "relay-form-error".into())
                        .text_color(t.error)
                        .child(ahjo_app_kit::widgets::select::label("form-error", problem)),
                )
            });
        let actions = div()
            .debug_selector(|| "relay-form-actions".into())
            .p(px(PAD))
            .flex()
            .justify_end()
            .gap(px(TAB_GAP))
            .child(
                kit::button(
                    t,
                    SharedString::from("relay-form-cancel"),
                    "Cancel",
                    Kind::Plain,
                )
                .debug_selector(|| "relay-form-cancel".into())
                .on_click(cx.listener(|page, _, _, cx| page.cancel_manage(cx))),
            )
            .child(go);
        Some(
            popup::form("relay-form-fields", fields, actions)
                .debug_selector(|| "relay-form".into())
                // Room to draft a relay in.
                .w(px(size::MEASURE))
                .into_any_element(),
        )
    }

    /// The relay's name in its head, or the field it is renamed in there.
    pub(super) fn relay_title(&self, t: &Theme, title: String) -> Div {
        let rename = self.manage.rename.as_ref();
        match rename.filter(|r| r.place == Place::Head) {
            Some(rename) => rename_field(t, rename)
                .flex_1()
                .flex()
                .items_center()
                .gap(px(TAB_GAP)),
            None => pane::title(t, title),
        }
    }
    /// The field a relay's name is edited in where it is listed at `place`.
    pub(super) fn row_rename(
        &self,
        t: &Theme,
        place: Place,
        node: &str,
        slug: &str,
    ) -> Option<Div> {
        let rename = self.manage.rename.as_ref()?;
        (rename.place == place && rename.node == node && rename.slug == slug)
            .then(|| rename_field(t, rename).w_full())
    }
}

fn rename_field(t: &Theme, rename: &Rename) -> Div {
    div()
        .min_w_0()
        .child(
            div()
                .debug_selector(|| "relay-form-name".into())
                .when(rename.place == Place::Head, |d| d.w(px(size::NOTICE)))
                .flex_shrink_1()
                .min_w_0()
                .child(rename.edit.clone()),
        )
        .when_some(rename.problem.clone(), |d, problem| {
            d.child(
                div()
                    .debug_selector(|| "relay-form-error".into())
                    .min_w_0()
                    .when(rename.place == Place::Head, |d| d.truncate())
                    .text_color(t.error)
                    .child(ahjo_app_kit::widgets::select::label("form-error", problem)),
            )
        })
}

fn rename_patch(title: &str) -> RelayChange {
    RelayChange::Title(title.into())
}

#[cfg(test)]
mod patch_tests {
    use super::*;

    #[test]
    fn rename_and_its_undo_decode() {
        edits::assert_board_edit_decodes(rename_patch("New relay title"));
        assert_patch_decodes(&rename_patch("Previous title"));
    }
}
