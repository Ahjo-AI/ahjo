//! The field a comment is written in, the same wherever one can go: the
//! field, and under it Discard and what adds the comment. It only draws:
//! the page keeps the draft, saves it, and says what went wrong.
use crate::theme::{Theme, size, theme};
use crate::widgets::field::TextField;
use crate::widgets::kit::{self, Kind};
use gpui::{
    App, ClickEvent, Context, Entity, IntoElement, RenderOnce, SharedString, Stateful, Window, div,
    prelude::*, px,
};

/// What Enter does in the field. Ctrl+Enter always tells the page
/// (`FieldEvent::SubmitAlt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keys {
    /// Enter adds the comment (`FieldEvent::Submit`), Shift+Enter starts a
    /// new line.
    EnterAdds,
    /// Enter starts a new line, Ctrl+Enter adds the comment.
    EnterBreaks,
}

impl Keys {
    fn tip(self) -> &'static str {
        match self {
            Keys::EnterAdds => "Enter; Shift+Enter starts a new line",
            Keys::EnterBreaks => "Ctrl+Enter",
        }
    }
}

/// The text field of a comment.
pub fn text(keys: Keys, cx: &mut Context<TextField>) -> TextField {
    let field = TextField::new(cx, INVITES);
    match keys {
        Keys::EnterAdds => field.multiline(),
        Keys::EnterBreaks => field.prose(),
    }
}

/// What an empty comment field says, wherever it stands.
pub const INVITES: &str = "Add a comment";
/// Takes back what was written, or gives up what could not be sent.
pub const DISCARD: &str = "Discard";
/// Sends a saved comment that did not reach its session once more.
pub const SEND_AGAIN: &str = "Send again";

/// Why what was written did not arrive: a line of its own between the text
/// and its acts, as wide as they are. `seen` is called whenever it is drawn
/// in view, so a page can take back a notice that says the same.
pub fn said(
    t: &Theme,
    selector: impl Into<String>,
    why: impl Into<SharedString>,
    seen: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Div {
    let (selector, why) = (selector.into(), why.into());
    div()
        .debug_selector(move || selector)
        .relative()
        .w_full()
        .text_size(px(size::SMALL))
        .text_color(t.error)
        .child(why)
        .child(kit::when_seen(seen))
}

type Seen = Box<dyn Fn(&mut Window, &mut App)>;
type Press = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

struct Act {
    id: SharedString,
    label: SharedString,
    tip: &'static str,
    kind: Kind,
    press: Press,
}

/// The field with its acts under it. Acts stand in the order they are
/// given.
#[derive(IntoElement)]
pub struct Comment {
    id: &'static str,
    field: Entity<TextField>,
    keys: Keys,
    gap: f32,
    saving: bool,
    said: Option<(String, Seen)>,
    acts: Vec<Act>,
}

/// `id` names the field to tests.
pub fn comment(id: &'static str, field: &Entity<TextField>, keys: Keys) -> Comment {
    Comment {
        id,
        field: field.clone(),
        keys,
        gap: size::HEAD_GAP,
        saving: false,
        said: None,
        acts: vec![],
    }
}

impl Comment {
    /// The room between the field and its acts, on a board that zooms.
    pub fn gap(mut self, gap: f32) -> Self {
        self.gap = gap;
        self
    }
    /// The comment is on its way: what adds it says so, and is not pressed.
    pub fn saving(mut self, saving: bool) -> Self {
        self.saving = saving;
        self
    }
    /// Why the last one did not arrive, and what is called when that is
    /// drawn in view ([`said`]).
    pub fn said(
        mut self,
        said: Option<String>,
        seen: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.said = said.map(|why| (why, Box::new(seen) as Seen));
        self
    }
    fn act(
        mut self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        tip: &'static str,
        kind: Kind,
        press: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.acts.push(Act {
            id: id.into(),
            label: label.into(),
            tip,
            kind,
            press: Box::new(press),
        });
        self
    }
    pub fn discard(
        self,
        id: impl Into<SharedString>,
        tip: &'static str,
        press: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.act(id, DISCARD, tip, Kind::Quiet, press)
    }
    /// Adds the comment and also sends it to `session`, on Ctrl+Enter.
    pub fn add_and_send(
        self,
        id: impl Into<SharedString>,
        session: &str,
        press: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        let label = format!("Add and send to {session}");
        self.act(id, label, "Ctrl+Enter", Kind::Plain, press)
    }
    /// The act that adds it: "Add comment", "Reply" or "Save edit".
    pub fn add(
        self,
        id: impl Into<SharedString>,
        label: &'static str,
        press: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        let tip = self.keys.tip();
        self.act(id, label, tip, Kind::Primary, press)
    }
}

impl RenderOnce for Comment {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t: Theme = theme(cx).clone();
        let id = self.id;
        let saving = self.saving;
        let acts = !self.acts.is_empty();
        let line = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(self.gap))
            .children(self.acts.into_iter().map(|act| -> Stateful<gpui::Div> {
                let saving = saving && act.kind == Kind::Primary;
                let label = if saving {
                    "Saving…".into()
                } else {
                    act.label
                };
                let selector = act.id.to_string();
                kit::button(&t, act.id, label, act.kind)
                    .debug_selector(move || selector)
                    .when(!act.tip.is_empty() && !saving, |b| {
                        b.tooltip(kit::tip(act.tip))
                    })
                    .when(!saving, |b| b.on_click(act.press))
            }));
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(self.gap))
            .child(div().debug_selector(move || id.into()).child(self.field))
            .children(
                self.said
                    .map(|(why, seen)| said(&t, format!("{id}-said"), why, seen)),
            )
            .when(acts, |d| d.child(line))
    }
}
