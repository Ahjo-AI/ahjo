//! A name renamed where it is shown (DESIGN.md, Act where it is), by one
//! rule on every page: Enter keeps what was typed, Escape puts the name
//! back, and the keyboard going anywhere else keeps what was typed, as
//! Enter does. Each edit ends once, so a page hears one of
//! [`InlineEditEvent::Committed`] or [`InlineEditEvent::Reverted`] however
//! the edit ended (an Escape that also moves the keyboard away is a
//! revert, not a revert and then a commit).
//!
//! The page owns where the field stands and what a name means: it starts
//! the edit with [`InlineEdit::start`], draws the view while
//! [`InlineEdit::is_editing`], and acts on the event. A rename the page
//! refuses (an empty or taken name) goes on with [`InlineEdit::resume`].
//! A name whose page keeps what is typed as a draft is edited by
//! [`InlineEdit::kept`]: the page hears each change, and the keyboard going
//! elsewhere, by Escape too, neither saves the draft nor drops it.
//! A rename standing on the app's stack as a layer gets Escape from the
//! shell, which closes the layer: its page reverts it there.

use crate::widgets::field::{self, FieldEvent, TextField};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Render,
    Subscription, Window, div, prelude::*,
};

/// How an edit ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InlineEditEvent {
    /// Enter, or the keyboard went elsewhere: the text as typed.
    Committed(String),
    /// Escape: the name stays as it was.
    Reverted,
    /// The text as typed so far, told only by a kept edit.
    Typed(String),
}

pub struct InlineEdit {
    field: Entity<TextField>,
    is_editing: bool,
    /// The page keeps what is typed, so Escape is the page's.
    is_kept: bool,
    _field: Vec<Subscription>,
}

impl EventEmitter<InlineEditEvent> for InlineEdit {}

impl InlineEdit {
    pub fn new(placeholder: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| TextField::new(cx, placeholder));
        let submit = cx.subscribe(&field, |edit, _, event: &FieldEvent, cx| {
            if matches!(event, FieldEvent::Submit) {
                edit.commit(cx);
            }
        });
        let focus = field.read(cx).focus_handle(cx);
        let blur = cx.on_blur(&focus, window, |edit, _, cx| edit.commit(cx));
        Self {
            field,
            is_editing: false,
            is_kept: false,
            _field: vec![submit, blur],
        }
    }

    /// An edit of `text` that is a draft its page keeps: open until the page
    /// drops it, and Enter commits it as often as it is pressed.
    pub fn kept(placeholder: &str, text: &str, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx, placeholder);
            field.set(text, false, cx);
            field
        });
        let told = cx.subscribe(&field, |edit, _, event: &FieldEvent, cx| {
            let text = edit.text(cx);
            match event {
                FieldEvent::Changed => cx.emit(InlineEditEvent::Typed(text)),
                FieldEvent::Submit | FieldEvent::SubmitAlt => {
                    cx.emit(InlineEditEvent::Committed(text))
                }
                _ => {}
            }
        });
        Self {
            field,
            is_editing: true,
            is_kept: true,
            _field: vec![told],
        }
    }

    /// The field typed in, for a page that puts its draft's text there.
    pub fn field(&self) -> &Entity<TextField> {
        &self.field
    }

    /// Edits `name`: all of it selected, the keyboard in it.
    pub fn start(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.field.update(cx, |f, cx| f.set(name, true, cx));
        self.is_editing = true;
        field::focus(&self.field, window, cx);
        cx.notify();
    }

    /// An edit is open: the page draws it.
    pub fn is_editing(&self) -> bool {
        self.is_editing
    }

    /// What is typed now.
    pub fn text(&self, cx: &App) -> String {
        self.field.read(cx).text.clone()
    }

    /// Ends the edit keeping what was typed, as Enter does; nothing when
    /// none is open. For a page closing what the rename stands over.
    pub fn commit(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.is_editing) {
            cx.emit(InlineEditEvent::Committed(self.text(cx)));
            cx.notify();
        }
    }

    /// Ends the edit putting the name back, as Escape does; nothing when
    /// none is open.
    pub fn revert(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.is_editing) {
            cx.emit(InlineEditEvent::Reverted);
            cx.notify();
        }
    }

    /// The page refused what was committed (it says why): the edit goes
    /// on with the text as typed.
    pub fn resume(&mut self, cx: &mut Context<Self>) {
        self.is_editing = true;
        cx.notify();
    }
}

impl Focusable for InlineEdit {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.read(cx).focus_handle(cx)
    }
}

impl Render for InlineEdit {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // In a flex row the field's percentage width needs a sized parent.
        div()
            .w_full()
            .on_key_down(cx.listener(|edit, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape"
                    && !e.keystroke.modifiers.modified()
                    && edit.is_editing
                    && !edit.is_kept
                {
                    edit.revert(cx);
                    cx.stop_propagation();
                }
            }))
            .child(self.field.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tab(Entity<InlineEdit>);

    impl Render for Tab {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().flex().items_center().child(self.0.clone())
        }
    }

    #[gpui::test]
    fn typed_name_is_visible_before_commit(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let (tab, cx) =
            cx.add_window_view(|window, cx| Tab(cx.new(|cx| InlineEdit::new("Name", window, cx))));
        let edit = tab.read_with(cx, |tab, _| tab.0.clone());
        cx.update(|window, cx| edit.update(cx, |e, cx| e.start("Sessions", window, cx)));
        cx.run_until_parked();
        cx.simulate_input("Tavern");
        cx.run_until_parked();
        edit.read_with(cx, |e, cx| {
            assert!(e.is_editing());
            assert_eq!(e.text(cx), "Tavern");
            let field = e.field.read(cx);
            let bounds = field.bounds().unwrap();
            let caret = field.caret().unwrap();
            assert!(
                bounds.contains(&caret.origin),
                "{caret:?} outside {bounds:?}"
            );
        });
    }

    #[gpui::test]
    fn a_kept_edit_tells_each_change_and_ends_on_nothing(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let (tab, cx) =
            cx.add_window_view(|_, cx| Tab(cx.new(|cx| InlineEdit::kept("Title", "Read", cx))));
        let edit = tab.read_with(cx, |tab, _| tab.0.clone());
        let heard = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
        let told = heard.clone();
        cx.update(|window, cx| {
            cx.subscribe(&edit, move |_, ev: &InlineEditEvent, _| {
                told.borrow_mut().push(ev.clone())
            })
            .detach();
            let field = edit.read(cx).field().clone();
            field::focus(&field, window, cx);
        });
        cx.run_until_parked();
        cx.simulate_input("!");
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| window.blur(cx));
        cx.run_until_parked();
        assert_eq!(*heard.borrow(), [InlineEditEvent::Typed("Read!".into())]);
        edit.read_with(cx, |e, cx| assert_eq!(e.text(cx), "Read!"));
    }
}
