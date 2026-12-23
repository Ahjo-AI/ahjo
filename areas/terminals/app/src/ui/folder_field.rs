//! The launcher's Folder field, as CHROTE's FolderField: one input that
//! takes a folder three ways. Untouched, the list under it offers the
//! launcher's folders; a fragment ranks them with every project on the
//! node; a path lists the folders under what is typed, on the launcher's
//! node. The rows are the kit's pick list: the pointer's motion, the wheel
//! and the arrows light one row, which Tab, a click or Enter takes; the
//! folder a launch takes is the one the field shows. Its rules live in
//! `store::folder`; this view draws it and carries the node's answers.

use crate::store::folder::{Enter, Folder, Want};
use crate::theme::{size, theme};
use ahjo_app_kit::Host;
use ahjo_app_kit::widgets::field::{FieldEvent, TextField};
use ahjo_app_kit::widgets::finder::marked_letters;
use ahjo_app_kit::widgets::kit;
use ahjo_app_kit::widgets::pick::Pick;
use ahjo_core::NodeId;
use ahjo_terminals_contract::commands::{ListProjects, SessionListFolders};
use gpui::{Context, Entity, EventEmitter, Focusable, Window, div, prelude::*, px};

const ROW_H: f32 = 20.;

pub enum FolderEvent {
    /// The field took the keyboard, where it is now on screen.
    Focused(Option<gpui::Bounds<gpui::Pixels>>),
    /// The folder a launch takes changed: typed, taken or gone into.
    Changed,
    /// Enter on the folder chosen: launch there.
    Submit,
    /// Tab with nothing left to complete: on to the next field.
    Next,
    /// Shift+Tab: to the field before.
    Back,
}

pub struct FolderField {
    id: usize,
    field: Entity<TextField>,
    host: Host,
    folder: Folder,
}

impl EventEmitter<FolderEvent> for FolderField {}

impl FolderField {
    pub fn new(id: usize, host: Host, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| TextField::new(cx, "~"));
        cx.subscribe_in(&field, window, |f: &mut Self, _, ev, window, cx| {
            f.on_field(ev, window, cx)
        })
        .detach();
        // Leaving the field ends the typing, as CHROTE's blur does.
        let focus = field.read(cx).focus_handle(cx);
        cx.on_blur(&focus, window, |f: &mut Self, _, cx| {
            f.folder.left();
            cx.notify();
        })
        .detach();
        Self {
            id,
            field,
            host,
            folder: Folder::default(),
        }
    }

    /// Writes a folder without it counting as typed.
    pub fn set(&mut self, value: &str, cx: &mut Context<Self>) {
        self.field.update(cx, |f, cx| f.set(value, false, cx));
        self.folder.write(value);
        cx.notify();
    }

    /// Where paths are listed and what is offered: the launcher's node now.
    pub fn serve(
        &mut self,
        node: &str,
        user: &str,
        offered: Vec<String>,
        home: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.folder.serve(node, user, offered, home);
        self.ask(cx);
    }

    /// Whether the field has the keyboard.
    pub fn holds_keyboard(&self, window: &Window, cx: &gpui::App) -> bool {
        self.field.read(cx).focus_handle(cx).is_focused(window)
    }

    /// The field's focus, which a layer holding it gives the keyboard to.
    pub fn keyboard(&self, cx: &gpui::App) -> gpui::FocusHandle {
        self.field.read(cx).focus_handle(cx)
    }

    /// Gives the field the keyboard with its text selected, so typing
    /// replaces it.
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.field
            .update(cx, |f, cx| f.set(&f.text.clone(), true, cx));
        ahjo_app_kit::widgets::field::focus(&self.field, window, cx);
    }

    pub fn reset_recent(&mut self) {
        self.folder.reset_recent();
    }

    /// The folder a launch takes now, as the field shows it.
    pub fn chosen(&self) -> String {
        self.folder.chosen()
    }

    /// The node's projects' folders, as it last said them.
    pub fn projects(&self) -> Vec<&str> {
        self.folder.projects()
    }

    /// Does `act` to the folder and tells the launcher when the folder a
    /// launch takes moved; a row lit alone is the field's own business.
    fn act<T>(&mut self, cx: &mut Context<Self>, act: impl FnOnce(&mut Folder) -> T) -> T {
        let before = self.folder.chosen();
        let out = act(&mut self.folder);
        if self.folder.chosen() != before {
            cx.emit(FolderEvent::Changed);
        }
        self.ask(cx);
        cx.notify();
        out
    }

    /// Writes what the folder now holds into the field.
    fn show(&mut self, cx: &mut Context<Self>) {
        let value = self.folder.value().to_string();
        if self.field.read(cx).text != value {
            self.field.update(cx, |f, cx| f.set(&value, false, cx));
        }
    }

    fn on_field(&mut self, ev: &FieldEvent, _window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            // Typing says so even when the folder chosen stays: what the
            // launcher said about the last value is out of date.
            FieldEvent::Changed => {
                let text = self.field.read(cx).text.clone();
                self.folder.typed(&text);
                self.ask(cx);
                cx.emit(FolderEvent::Changed);
                cx.notify();
            }
            FieldEvent::Focused => {
                if self.act(cx, Folder::focused) {
                    self.field.update(cx, |f, cx| f.select_everything(cx));
                }
                cx.emit(FolderEvent::Focused(self.field.read(cx).bounds()));
            }
            FieldEvent::Up | FieldEvent::Down => {
                let down = matches!(ev, FieldEvent::Down);
                self.act(cx, |f| f.step(down));
            }
            FieldEvent::Tab => match self.act(cx, Folder::tab) {
                Some(_) => self.show(cx),
                None => cx.emit(FolderEvent::Next),
            },
            FieldEvent::TabBack => cx.emit(FolderEvent::Back),
            FieldEvent::Submit => {
                let enter = self.act(cx, Folder::enter);
                self.show(cx);
                if matches!(enter, Enter::Launch(_)) {
                    cx.emit(FolderEvent::Submit);
                }
            }
            _ => {}
        }
    }

    /// What the user did to a row: the pointer lit it, or a click goes
    /// into its folder as Tab does, listing what is in it.
    fn on_pick(&mut self, pick: &Pick<String>, cx: &mut Context<Self>) {
        match pick {
            Pick::Point(path) => {
                if self.folder.point(path) {
                    cx.notify();
                }
            }
            Pick::Take(path) => {
                if self.act(cx, |f| f.take(path)).is_some() {
                    self.show(cx);
                }
            }
            // The second click of a double click lands in the folder the
            // first went into: one click is one folder deeper.
            Pick::Act(_) => {}
        }
    }

    /// Asks the node what the folder wants, each answer handed back
    /// whenever it comes; one for a node or folder no longer shown is
    /// kept and not listed.
    fn ask(&mut self, cx: &mut Context<Self>) {
        for want in self.folder.wants() {
            match want {
                Want::Folders { node, dir } => {
                    let task = self.host.call(
                        NodeId(node.clone()),
                        SessionListFolders { path: dir.clone() },
                        cx,
                    );
                    cx.spawn(async move |this, cx| {
                        let answer = task.await.map(|a| a.folders).map_err(|e| e.message);
                        let _ = this.update(cx, |f, cx| {
                            f.act(cx, |folder| folder.listed_by(&node, &dir, answer));
                        });
                    })
                    .detach();
                }
                // Its answer is the node's last walk, so it comes at once;
                // one made since shows on the next ask.
                Want::Projects { node } => {
                    let task = self
                        .host
                        .call(NodeId(node.clone()), ListProjects::default(), cx);
                    cx.spawn(async move |this, cx| {
                        let answer = task.await.map(|a| a.projects).map_err(|e| e.message);
                        let _ = this.update(cx, |f, cx| {
                            f.act(cx, |folder| folder.projects_of(&node, answer));
                        });
                    })
                    .detach();
                }
            }
        }
    }
}

impl Render for FolderField {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let shown = self.folder.shown();
        // An empty field launches in the folder it shows dim.
        self.field
            .update(cx, |f, _| f.set_placeholder(&shown.placeholder));
        let lit_key = shown.lit.map(|i| shown.rows[i].path.clone());
        let picks = self
            .folder
            .highlight()
            .rows(
                format!("folder-rows-{}", self.id),
                cx,
                cx.listener(|f, pick, _, cx| f.on_pick(pick, cx)),
            )
            // Lit as Enter would take it: a fragment's best match too.
            .lit(lit_key)
            .keeps(&self.field.read(cx).focus_handle(cx));
        let mut body = picks
            .scroll()
            .debug_selector({
                let id = self.id;
                move || format!("folder-list-{id}")
            })
            .h(px(ROW_H * shown.room as f32));
        if shown.rows.is_empty() {
            body = body.child(kit::note(&t, shown.note.clone(), None));
        }
        for (n, row) in shown.rows.iter().enumerate() {
            let path = row.path.clone();
            let lit = shown.lit == Some(n);
            body = body.child(
                picks
                    .row(path.clone())
                    .debug_selector({
                        let id = self.id;
                        let path = path.clone();
                        move || format!("folder-row-{id}-{path}")
                    })
                    .flex_none()
                    .h(px(ROW_H))
                    .px(px(4.))
                    .flex()
                    .items_center()
                    .rounded(px(size::RADIUS_SMALL))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(size::NOTE))
                    // The folder a launch takes reads whole; the others
                    // dim, the lit one too, so the fill marks what Enter
                    // would take and the text where the launch goes.
                    .text_color(if shown.chosen == Some(n) {
                        t.text
                    } else {
                        t.text2
                    })
                    // Its middle gives way: the end of a path says which
                    // folder it is.
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis_middle()
                            .when(lit, |d| {
                                let id = self.id;
                                let path = path.clone();
                                d.debug_selector(move || format!("folder-lit-{id}-{path}"))
                            })
                            .child(marked_letters(&row.path, &row.at, &t)),
                    )
                    // A note cut short reads whole on hover.
                    .when_some(row.note.clone(), |d, note| {
                        d.tooltip(kit::tip(note.clone())).child(
                            div()
                                .flex_none()
                                .max_w(px(size::FINDER_FOUND_BY))
                                .pl(px(8.))
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_size(px(size::SMALL))
                                .text_color(t.dim)
                                .child(note),
                        )
                    }),
            );
        }
        // Projects the node could not say are not quietly missing.
        let failed = shown.failed.map(|why| kit::note(&t, why, Some(t.dim)));
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(self.field.clone())
            .child(kit::label(&t, shown.label))
            .child(body)
            .children(failed)
    }
}
