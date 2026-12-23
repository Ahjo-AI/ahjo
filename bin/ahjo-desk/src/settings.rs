//! Settings: how the Desk looks and behaves, set where he answers and kept
//! in `desk.json`, a layer over the window that Escape closes. The theme
//! is chosen with the kit's picker, as in Ahjo Swarm.

use crate::app::{DeskApp, Reach};
use crate::connections;
use crate::desk::Order;
use crate::tokens::{self, GAP, GAP_SMALL, META, PAD};
use crate::views::{button, chip};
use ahjo_app_kit::connection::ConnectionEdit;
use ahjo_app_kit::popup::{self, OpensPopupOnClick};
use ahjo_app_kit::theme::{Direction, Theme, theme};
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::{pane, theme_picker};
use ahjo_app_kit::zoom::{Zoom, app as zoom};

use gpui::{
    AnyElement, ClickEvent, Context, Div, Entity, FocusHandle, FontWeight, Hsla, IntoElement,
    Render, SharedString, Window, div, prelude::*, px,
};

/// Settings as a layer on the Desk's frame: drawn from the app's state,
/// over the whole window, with the keyboard in it.
pub struct SettingsLayer {
    app: Entity<DeskApp>,
    pub focus: FocusHandle,
}

impl SettingsLayer {
    pub fn new(app: Entity<DeskApp>, cx: &mut Context<Self>) -> Self {
        cx.observe(&app, |_, _, cx| cx.notify()).detach();
        Self {
            app,
            focus: cx.focus_handle(),
        }
    }
}

impl Render for SettingsLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let page = self
            .app
            .update(cx, |app, cx| app.settings_view(&t, window, cx));
        div()
            .id("settings-layer")
            .debug_selector(|| "settings-layer".into())
            .track_focus(&self.focus)
            .size_full()
            .bg(t.bg)
            .text_color(t.text)
            .child(page)
    }
}

impl DeskApp {
    pub fn settings_view(
        &mut self,
        t: &Theme,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let page = div()
            .w_full()
            .max_w(px(tokens::SETTINGS_W))
            .flex()
            .flex_col()
            .gap(px(tokens::SECTION_GAP))
            .py(px(tokens::SECTION_GAP))
            .px(px(PAD))
            // The shell draws the close control at the window's top right.
            .child(kit::page_title(t, "Settings"))
            .child(self.reading(t, cx))
            .child(self.answering(t, cx))
            .child(self.telling(t, cx))
            .children(self.connections_kept(t, cx))
            .child(self.desks_kept(t, cx))
            .child(self.version(t, cx));
        pane::scroll("settings")
            .size_full()
            .items_center()
            .child(page.flex_none())
            .into_any_element()
    }

    /// The theme's row: the kit's picker, which can follow Ahjo Swarm.
    fn theme_row(&mut self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let follows = Direction::from_key(&self.config.theme).is_none();
        row(
            t,
            "Theme",
            if follows {
                "As in Ahjo Swarm: the Desk follows the theme chosen there."
            } else {
                "The Desk's own. Up and Down try one, Enter keeps it."
            },
            theme_picker::button(t, "theme-open").on_popup_click(popup::to_page(
                cx.entity().downgrade(),
                |app, spot, window, cx| app.pick_theme(spot, window, cx),
            )),
        )
    }

    fn reading(&mut self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let theme = self.theme_row(t, cx);
        let size = self.app_size;
        let step = |id: &'static str, words: &'static str, z: Zoom| {
            button(t, id, words, Kind::Plain).on_click(
                cx.listener(move |app, _: &ClickEvent, window, cx| app.zoom_app(z, 1, window, cx)),
            )
        };
        let mut order = div().flex().flex_wrap().gap(px(GAP_SMALL));
        for o in Order::ALL {
            order = order.child(
                chip(
                    t,
                    SharedString::from(format!("order-{o:?}")),
                    o.label(),
                    self.config.order == o,
                    None,
                )
                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.set_order(o, cx))),
            );
        }
        section(t, "Reading", None)
            .child(theme)
            .child(row(
                t,
                "Size",
                "The whole Desk, text and pictures alike. Ctrl+= and Ctrl+- anywhere.",
                div()
                    .flex()
                    .items_center()
                    .gap(px(GAP_SMALL))
                    .child(step("size-down", "−", Zoom::Out))
                    .child(
                        div()
                            .min_w(px(48.))
                            .text_center()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{size}%")),
                    )
                    .child(step("size-up", "+", Zoom::In))
                    .when(size != zoom::DEFAULT, |d| d.child(step("size-reset", "Reset", Zoom::Reset))),
            ))
            .child(row(
                t,
                "Waiting list",
                match self.config.order {
                    Order::Quickest => "Quick asks first: each answer frees an agent, and quick ones free the most soonest.",
                    Order::Oldest => "The agent that has waited longest first.",
                    Order::Newest => "What just came in first.",
                    Order::ByProject => "Each project's asks together under its picture, the newest first in each.",
                },
                order,
            ))
            .child(row(
                t,
                "Put the list away",
                "The answer and the picture take its room. Ctrl+B anywhere.",
                kit::toggle(t, "fold-list-setting", self.config.fold_list)
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.toggle_fold(cx))),
            ))
    }

    /// Which Ahjo this is, and what moved in each version.
    fn version(&mut self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let words =
            ahjo_app_kit::widgets::what_moved::row_words(&self.versions, env!("AHJO_VERSION"));
        let any = !self.versions.is_empty();
        section(t, "Ahjo", None).child(row(
            t,
            "Version",
            &words,
            div().when(any, |d| {
                d.child(
                    button(t, "what-moved-open", "What moved", Kind::Plain).on_popup_click(
                        popup::to_page(cx.entity().downgrade(), |app, spot, window, cx| {
                            app.show_moved(spot, window, cx)
                        }),
                    ),
                )
            }),
        ))
    }

    fn answering(&mut self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let enter = self.config.enter_sends;
        section(t, "Answering", None).child(row(
            t,
            "Enter sends",
            if enter {
                "Enter sends your answer; Shift+Enter starts a new line."
            } else {
                "Enter starts a new line; Ctrl+Enter sends."
            },
            kit::toggle(t, "enter-sends", enter).on_click(
                cx.listener(|app, _: &ClickEvent, window, cx| app.toggle_enter_sends(window, cx)),
            ),
        ))
    }

    fn telling(&mut self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let on = self.config.tell_session;
        let check = match &self.node_check {
            None => None,
            Some(Ok(w)) => Some((w.clone(), t.done)),
            Some(Err(e)) => Some((e.message.clone(), t.error)),
        };
        section(t, "Telling the agent", None)
            .child(row(
                t,
                "Tell its session when I send",
                "The agent that asked hears at once, in its session, that you answered and how to read it: it need not keep looking. Asks posted before this was there do not say their session.",
                kit::toggle(t, "tell-session", on).on_click(
                    cx.listener(|app, _: &ClickEvent, _, cx| app.toggle_tell(cx)),
                ),
            ))
            .when(on, |d| {
                d.child(row(
                    t,
                    "Through the node",
                    "The Ahjo Swarm node that reaches the sessions. Left empty, the one Ahjo Swarm uses.",
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(GAP_SMALL))
                        .w(px(tokens::SETTINGS_FIELD))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(GAP_SMALL))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(self.node_field.clone()),
                                )
                                .child(button(t, "node-check", "Check", Kind::Plain).on_click(
                                    cx.listener(|app, _: &ClickEvent, _, cx| app.check_node(cx)),
                                )),
                        )
                        .children(check.map(|(w, c)| {
                            div().text_size(px(META)).text_color(c).child(w)
                        })),
                ))
                .child(row(
                    t,
                    "Start fresh sessions with",
                    "When an answer's session is gone and none works on its project, the Desk offers to start one running this agent of the node's launcher, by its id (claude-code, codex), with its configured model and effort. Left empty, the launcher's first.",
                    div()
                        .w(px(tokens::SETTINGS_FIELD))
                        .child(self.agent_field.clone()),
                ))
            })
    }

    /// What each desk server is connected to, working or not, each turned
    /// on or off there: the switch is the server's, the same from every
    /// machine. None for the program before Ahjo Desk.
    fn connections_kept(&self, t: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let mut list = div().flex().flex_col();
        let is_one = self.connections.len() == 1;
        for (s, (server, home)) in self.connections.iter().enumerate() {
            let at = |words: String| match is_one {
                true => words,
                false => format!("{words} · {server}"),
            };
            let rows = match &home.listed {
                None => continue,
                Some(Ok(rows)) => rows,
                Some(Err(e)) => {
                    list = list.child(state_row(
                        t,
                        t.error,
                        "Connections",
                        at(e.message.clone()),
                        t.text2,
                    ));
                    continue;
                }
            };
            for (r, row) in rows.iter().enumerate() {
                let (dot, state) = match (row.on, row.working, &row.why) {
                    (true, true, _) => (t.done, "working".to_owned()),
                    (true, false, Some(why)) => (t.error, format!("not working: {why}")),
                    (true, false, None) => (t.dim, "reaching…".to_owned()),
                    (false, ..) if row.instance.is_some() => (t.dim, "off".to_owned()),
                    (false, ..) => (t.dim, "none connected yet".to_owned()),
                };
                let name = ahjo_app_kit::connection::title(&row.product, row.instance.as_deref());
                let switch = row.instance.clone().map(|instance| {
                    let change = ConnectionEdit {
                        product: row.product.clone(),
                        instance,
                        on: !row.on,
                    };
                    let server = server.clone();
                    kit::toggle(t, ("connection", s * 100 + r), row.on)
                        .debug_selector(move || format!("connection-{s}-{r}"))
                        .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                            app.connect(&server, change.clone(), cx)
                        }))
                });
                list = list.child(state_row(t, dot, &name, at(state), t.text2).children(switch));
            }
        }
        let is_read = self.connections.values().any(|home| home.listed.is_some());
        is_read.then(|| {
            section(
                t,
                "Connections",
                Some("Your answers are kept as pages in Ahjo Brain, for each desk whose settings name a folder there."),
            )
            .child(list)
        })
    }

    /// Every desk the Desk found, each turned on or off: one off
    /// is not read, and its asks are not listed. A paused or retired
    /// project's desk starts off.
    fn desks_kept(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let mut list = div().flex().flex_col();
        for (d, desk) in self.desks.iter().enumerate() {
            let (dot, state) = match (&desk.reach, desk.shown) {
                (_, false) => (
                    t.dim,
                    match &desk.status {
                        Some(status) => format!("off · its project is {status}"),
                        None if !desk.place.repo.is_empty() && !self.statuses_known() => {
                            "reaching…".to_string()
                        }
                        None => "off".to_string(),
                    },
                ),
                (Reach::Ok, true) => (t.done, "answering".to_string()),
                (Reach::Loading | Reach::Away(_), true) => (t.dim, desk.state()),
                (Reach::Failed(e), true) => (t.error, e.message.clone()),
            };
            let state = format!("{state} · {}", desk.place.url);
            let ink = if desk.shown { t.text2 } else { t.dim };
            list = list.child(
                state_row(t, dot, &desk.name(), state, ink).child(
                    kit::toggle(t, ("desk-shown", d), desk.shown)
                        .debug_selector(move || format!("desk-shown-{d}"))
                        .on_click(
                            cx.listener(move |app, _: &ClickEvent, _, cx| app.toggle_desk(d, cx)),
                        ),
                ),
            );
        }
        let kept = self
            .config
            .path()
            .map(|p| format!("Settings are kept in {}.", p.display()))
            .unwrap_or_default();
        section(
            t,
            "Desks",
            Some(
                "The desks the Desk found. One turned off is not read and its asks are not listed; a paused or retired project's desk starts off.",
            ),
        )
        .child(list)
        .child(div().text_size(px(META)).text_color(t.dim).child(kept))
    }
}

/// A section: its name, a line on it, and what it holds.
fn section(t: &Theme, name: &str, about: Option<&str>) -> Div {
    div().flex().flex_col().gap(px(GAP)).child(
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(kit::group_label(t, name))
            .children(about.map(|a| {
                div()
                    .text_size(px(META))
                    .text_color(t.dim)
                    .child(a.to_string())
            })),
    )
}

/// Something the Desk reaches: whether it does, its name and its state.
/// Its switch is the caller's to add.
fn state_row(t: &Theme, dot: Hsla, name: &str, state: String, ink: Hsla) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(GAP_SMALL))
        .py(px(GAP_SMALL))
        .border_t_1()
        .border_color(t.divider)
        .child(div().size(px(tokens::DOT)).rounded_full().bg(dot))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().truncate().child(name.to_string()))
                .child(
                    div()
                        .text_size(px(META))
                        .truncate()
                        .text_color(ink)
                        .child(state),
                ),
        )
}

/// A setting: its name and what it does on the left, its control on the
/// right.
fn row(t: &Theme, name: &str, about: &str, control: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(PAD))
        .py(px(GAP_SMALL))
        .border_t_1()
        .border_color(t.divider)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(px(tokens::BODY)).child(name.to_string()))
                .child(
                    div()
                        .text_size(px(META))
                        .text_color(t.text2)
                        .child(about.to_string()),
                ),
        )
        .child(div().flex_none().child(control))
}
