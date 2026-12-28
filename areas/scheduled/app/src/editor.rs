//! How the editor looks: a prompt written, sent to and timed, in a popup
//! beside the slot pressed on the week (a new one) or beside Edit (an
//! existing one), and as a card in the panel. The same editor for all: the
//! time is typed, the largest thing in it, with what it means beside it;
//! the quick times fill it; and Repeat holds one choice in words, read from
//! the draft's day (AH83 journey 5), with Every and Cron as the advanced
//! choices behind its "⋯".

use ahjo_app_kit::popup::{self, OpensPopup};
use ahjo_app_kit::theme::{Theme, size, theme};
use ahjo_app_kit::widgets::field::TextField;
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_scheduled_contract::{Target, schedule};
use gpui::{
    AnyElement, App, Context, Div, Entity, MouseButton, SharedString, Window, div, prelude::*, px,
};

use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::widgets::finder::Choice;

use crate::draft::Said;
use crate::form::{self, Mode, PromptForm, ScheduleForm, WEEKDAYS};
use crate::prompt_editor::{Place, PromptEditor};
use crate::quick::Quick;
use crate::tokens::*;
use crate::when;

impl Render for PromptEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.draw(window, cx)
    }
}

impl PromptEditor {
    /// The editor's content, while a form is open: what to say and to
    /// whom, when, and the verb, a line between them. No title: it stands
    /// beside the time it was opened from, or under the panel's own.
    pub(crate) fn draw(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx).clone();
        self.keep_time(window, cx);
        let Some(form) = self.draft.form().cloned() else {
            return div().into_any_element();
        };
        let in_panel = self.place == Place::Panel;
        // The lines between the parts reach the card's edges; in the popup,
        // whose × has a column of its own, they are as wide as the text.
        let sides = |d: Div| match in_panel {
            true => d.px(px(PART_X)),
            false => d.mx(px(size::PAD)),
        };
        let part = || {
            sides(div())
                .py(px(PART_Y))
                .flex()
                .flex_col()
                .gap(px(EDITOR_GAP))
        };
        let body = div()
            .flex()
            .flex_col()
            .child(
                part()
                    .child(
                        div()
                            .debug_selector(|| "scheduled-prompt".into())
                            .child(self.fields.prompt.clone()),
                    )
                    .child(self.targets(&t, &form, cx)),
            )
            .child(
                part()
                    .border_t_1()
                    .border_color(t.divider)
                    .child(self.time(&t, &form, window, cx))
                    .when(form.schedule.mode == Mode::Once, |d| {
                        d.child(self.quick_times(&t, &form.schedule, cx))
                    })
                    .when(self.shows_repeat(&form.schedule), |d| {
                        d.child(self.repeats(&t, &form.schedule, window, cx))
                    }),
            );
        let footer = sides(self.footer(&t, &form, cx))
            .py(px(EDITOR_GAP))
            .border_t_1()
            .border_color(t.divider);
        if in_panel {
            let edge = if self.has_keys(window, cx) {
                t.accent
            } else {
                t.divider
            };
            return div()
                .debug_selector(|| "scheduled-form".into())
                .flex()
                .flex_col()
                .bg(t.surface)
                .border_1()
                .border_color(edge)
                .rounded(px(size::RADIUS_PANEL))
                .text_color(t.text)
                .child(body)
                .child(footer)
                .into_any_element();
        }
        popup::form("scheduled-form-fields", body, footer)
            .debug_selector(|| "scheduled-form".into())
            .w(px(EDITOR_W))
            .text_color(t.text)
            .into_any_element()
    }

    /// The way to a repeat, or once that is open the zone, which a one-off
    /// here never needs; what the draft has to say; and the verb.
    fn footer(&self, t: &Theme, form: &PromptForm, cx: &mut Context<Self>) -> Div {
        let verb = if form.id.is_some() {
            "Save"
        } else if form.copy_of.is_some() {
            "Save copy"
        } else {
            "Schedule"
        };
        let acts = div()
            .flex()
            .items_center()
            .gap(px(TIME_GAP))
            .when(!self.shows_repeat(&form.schedule), |d| {
                d.child(
                    kit::button(t, "form-repeat", "Repeat…", Kind::Quiet)
                        .debug_selector(|| "form-repeat".into())
                        // Its words line up with what stands over them.
                        .ml(px(-QUIET_X))
                        .on_click(cx.listener(|editor, _, _, cx| {
                            editor.is_repeat_open = true;
                            cx.notify();
                        })),
                )
            })
            // "Every" counts minutes, which no zone changes.
            .when(
                self.shows_repeat(&form.schedule) && form.schedule.mode != Mode::Every,
                |d| d.child(self.zone(t, &form.schedule, cx)),
            )
            .child(div().flex_1())
            // A popup is left with Escape; the panel stays, so its draft is
            // let go here.
            .when(self.place == Place::Panel && self.is_held(), |d| {
                d.child(
                    kit::button(t, "form-cancel", "Cancel", Kind::Quiet)
                        .debug_selector(|| "form-cancel".into())
                        .on_click(cx.listener(|editor, _, _, cx| editor.cancel(cx))),
                )
            })
            .child(
                kit::button(t, "form-save", verb, Kind::Primary)
                    .debug_selector(|| "form-save".into())
                    .tooltip(kit::tip("Ctrl+Enter"))
                    .when(self.draft.busy(), |b| b.opacity(BUSY))
                    .on_click(cx.listener(|editor, _, _, cx| editor.save(cx))),
            );
        div()
            .flex()
            .flex_col()
            .gap(px(EDITOR_GAP))
            .children(self.said(t, form))
            .child(acts)
    }

    /// What the draft has to say: why it was not saved, a word about it.
    /// What is wrong with its time is said beside the time.
    fn said(&self, t: &Theme, form: &PromptForm) -> Option<Div> {
        let (text, colour) = match self.draft.said()? {
            Said::Error(e) if form.schedule.error() == Some(e.as_str()) => return None,
            Said::Error(e) if e == when::PASSED => return None,
            Said::Error(e) => (e.clone(), t.error),
            Said::Note(n) => (n.clone(), t.text2),
        };
        Some(banner(text).text_color(colour))
    }

    /// Who it goes to: the sessions chosen, each let go by its ×, then the
    /// finder over every session it may go to. A prompt's sessions are on
    /// one node, so an edited prompt offers only its own.
    pub(crate) fn targets(&self, t: &Theme, form: &PromptForm, cx: &mut Context<Self>) -> Div {
        let nodes: Vec<_> = self
            .host
            .nodes(cx)
            .into_iter()
            .filter(|n| form.id.is_none() || n.id.as_str() == form.node)
            .map(|n| {
                let sessions = self.sessions_on(n.id.as_str(), cx);
                (n, sessions)
            })
            .collect();
        let several = nodes.len() > 1;
        let mut choices = vec![];
        let mut running = vec![];
        for (node, sessions) in &nodes {
            let id = node.id.as_str();
            for s in sessions {
                let target = s.target();
                running.push((id.to_string(), target.clone()));
                choices.push(Choice {
                    id: choice_id(id, &target).into(),
                    label: target_name(&target),
                    detail: several.then(|| node.name.clone()),
                    ..Choice::default()
                });
            }
        }
        let chosen: Vec<SharedString> = form
            .targets
            .iter()
            .map(|target| choice_id(&form.node, target).into())
            .collect();
        self.fields
            .send_to
            .update(cx, |f, _| f.offer(None, choices, vec![], chosen));
        let mut picked = div().flex().flex_wrap().items_center().gap(px(TOGGLE_GAP));
        for target in &form.targets {
            let live = running.iter().any(|(n, r)| *n == form.node && r == target);
            let key = target_key(target);
            let (node, session) = (form.node.clone(), target.clone());
            picked = picked.child(
                div()
                    .debug_selector({
                        let s = format!("chosen-{key}");
                        move || s
                    })
                    .h(px(CHIP_H))
                    .pl(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .rounded(px(size::RADIUS))
                    .bg(t.raised)
                    .when(!live, |d| d.text_color(t.dim))
                    .child(target_name(target))
                    .when(!live, |d| {
                        d.child(
                            div()
                                .text_size(px(size::SMALL))
                                .pl(px(4.))
                                .child("not running now"),
                        )
                    })
                    .child(
                        kit::cross(t, format!("let-go-{key}"))
                            .debug_selector({
                                let s = format!("let-go-{key}");
                                move || s
                            })
                            .on_click(cx.listener(move |editor, _, _, cx| {
                                editor.pick(&node, &session, cx)
                            })),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(TOGGLE_GAP))
            .when(!form.targets.is_empty(), |d| d.child(picked))
            // The panel's session is filled in; let go, another is found.
            .when(self.has_finder(form), |d| {
                d.child(
                    div()
                        .debug_selector(|| "scheduled-send-to".into())
                        .child(self.fields.send_to.clone()),
                )
            })
    }

    /// When, the largest thing in the editor: the time as it is typed, or
    /// Every's number or Cron's text where it stands, and beside it what
    /// that means, as it is typed.
    fn time(&self, t: &Theme, form: &PromptForm, window: &Window, cx: &mut Context<Self>) -> Div {
        let fields = &self.fields;
        let s = &form.schedule;
        let now = jiff::Timestamp::now();
        let (field, name) = match s.mode {
            Mode::Every => (&fields.every, "scheduled-every"),
            Mode::Cron => (&fields.cron, "scheduled-cron"),
            _ => (&fields.time, "scheduled-time"),
        };
        let (said, is_wrong) = match s.read_back(now) {
            Ok((words, next)) => (
                vec![words].into_iter().chain(next).collect(),
                form.is_over(now),
            ),
            Err(why) => (vec![why.to_string()], true),
        };
        let letters = field.read(cx).text.chars().count() + 1;
        let field = underlined(t, field, is_wrong, window, cx).debug_selector(|| name.into());
        let field = match s.mode {
            Mode::Cron => field.w_full(),
            _ => field
                .flex_none()
                .max_w_full()
                .w(px(letters.max(TIME_LETTERS) as f32 * TIME_TEXT * LETTER_W))
                .on_scroll(cx.listener(|editor, e: &gpui::ScrollEvent, _, cx| {
                    if editor.draft.form().is_some_and(|f| f.schedule.has_time()) {
                        let turned = e.delta.pixel_delta(px(size::CONTROL)).y;
                        editor.turn_time(turned / px(size::CONTROL), cx);
                        cx.stop_propagation();
                    }
                })),
        };
        let mut means = div()
            .flex_1()
            .min_w(px(MEANS_LEAST))
            .flex()
            .flex_col()
            .whitespace_normal();
        for (i, line) in said.into_iter().enumerate() {
            let colour = match (is_wrong, i) {
                (true, _) => t.error,
                (false, 0) => t.text,
                (false, _) => t.text2,
            };
            means = means.child(banner(line).text_color(colour));
        }
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(TIME_GAP))
            .gap_y(px(TOGGLE_GAP))
            .child(field)
            .child(means)
    }

    /// The times said in a word, the coming ones only. The field shows the
    /// one pressed, so the buttons do not.
    fn quick_times(&self, t: &Theme, s: &ScheduleForm, cx: &mut Context<Self>) -> Div {
        let now = s.clock(jiff::Timestamp::now());
        let mut row = div()
            .debug_selector(|| "scheduled-quick".into())
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(TOGGLE_GAP));
        for quick in Quick::ALL {
            let Some(at) = quick.at(&now, self.reset) else {
                continue;
            };
            let time = at.strftime("%H:%M");
            let label = match quick {
                Quick::InHour => "In 1 hour".to_string(),
                Quick::Tonight => format!("Tonight {time}"),
                Quick::Tomorrow => format!("Tomorrow {time}"),
                Quick::Reset if at.date() == now.date() => format!("Limit resets {time}"),
                Quick::Reset => format!("Limit resets {}", at.strftime("%a %H:%M")),
            };
            row = row.child(
                kit::button(t, quick.id(), label, Kind::Plain)
                    .debug_selector(move || quick.id().into())
                    .on_click(cx.listener(move |editor, _, _, cx| editor.choose_quick(quick, cx))),
            );
        }
        row
    }

    /// Whether the Repeat choices are shown: asked for, chosen, or needed
    /// to say which zone's clock the time is on.
    fn shows_repeat(&self, s: &ScheduleForm) -> bool {
        self.is_repeat_open || s.mode != Mode::Once || s.zone_name() != form::local_zone()
    }

    /// One Repeat choice in words (Once, Daily, Weekdays, Weekly, Monthly,
    /// read from the draft's day), with Every and Cron as the advanced
    /// choices behind the "⋯"; under it what the choice needs besides the
    /// time (Weekly's days, Monthly's day, Every's unit).
    fn repeats(&self, t: &Theme, s: &ScheduleForm, window: &Window, cx: &mut Context<Self>) -> Div {
        let mut repeat = div()
            .debug_selector(|| "scheduled-repeat".into())
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(TOGGLE_GAP));
        for (mode, label) in REPEATS {
            let selector = format!("mode-{label}");
            repeat = repeat.child(
                toggle(t, selector.clone(), label, s.mode == mode)
                    .debug_selector(move || selector)
                    .tooltip(kit::tip(s.repeat_words(mode)))
                    .on_click(cx.listener(move |editor, _, _, cx| editor.repeat(mode, cx))),
            );
        }
        let mode = s.mode;
        // Filled while an advanced choice is on; the time over it says
        // which, so the Repeat row keeps to one line.
        let advanced = matches!(mode, Mode::Every | Mode::Cron);
        let tip = match mode {
            Mode::Every => "Every few minutes or hours (chosen), or Cron",
            Mode::Cron => "Cron (chosen), or every few minutes or hours",
            _ => "Every few minutes or hours, or Cron",
        };
        repeat = repeat.child(
            toggle(t, "scheduled-more".into(), "⋯", advanced)
                .debug_selector(|| "scheduled-more".into())
                .tooltip(kit::tip(tip))
                .on_popup(
                    MouseButton::Left,
                    self.host
                        .menu_from(cx.entity().downgrade(), move |_, _, cx| {
                            advanced_choices(mode, cx)
                        }),
                ),
        );

        let row = || div().flex().flex_wrap().items_center().gap(px(TOGGLE_GAP));
        let needs = match s.mode {
            Mode::Weekly => {
                let pressed = s.days();
                let mut days = div().flex().items_center().gap(px(DAY_GAP));
                for (value, short, long) in WEEKDAYS {
                    let letter = &short[..1];
                    let selector = format!("day-{short}");
                    days = days.child(
                        toggle(t, selector.clone(), letter, pressed.contains(&value))
                            .debug_selector(move || selector)
                            .w(px(DAY_W))
                            .px(px(0.))
                            .tooltip(kit::tip(long))
                            .on_click(cx.listener(move |editor, _, _, cx| {
                                editor.draft.change(|f| f.schedule.press_day(value));
                                cx.notify();
                            })),
                    );
                }
                Some(row().child(days))
            }
            Mode::Every => {
                let units = row().child(unit(t, "minutes", false, s.every_hours, cx));
                Some(units.child(unit(t, "hours", true, s.every_hours, cx)))
            }
            Mode::Monthly => {
                let is_wrong = !(1..=31).contains(&s.day_of_month);
                Some(row().child("On day").child(
                    underlined(t, &self.fields.day, is_wrong, window, cx).w(px(SHORT_FIELD)),
                ))
            }
            Mode::Once | Mode::Daily | Mode::Weekdays | Mode::Cron => None,
        };
        div()
            .flex()
            .flex_col()
            .gap(px(EDITOR_GAP))
            .child(repeat)
            .children(needs)
    }

    /// Which zone's clock the time is on, said quietly, changed from its
    /// menu.
    fn zone(&self, t: &Theme, s: &ScheduleForm, cx: &mut Context<Self>) -> impl IntoElement {
        // `Local` is shown as the zone its node names for it.
        let named = s.zone_name().to_string();
        let zone = if schedule::is_local(&s.timezone) {
            match &s.node_zone {
                Some(zone) => format!("The node's own zone: {zone}"),
                None => "The node's own zone, which it does not say".into(),
            }
        } else {
            named.clone()
        };
        kit::button(t, "scheduled-zone", zone_short(&named), Kind::Quiet)
            .debug_selector(|| "scheduled-zone".into())
            .ml(px(-QUIET_X))
            .tooltip(kit::tip(zone))
            .on_popup(
                MouseButton::Left,
                self.host
                    .menu_from(cx.entity().downgrade(), |editor, _, cx| zones(editor, cx)),
            )
    }
}

/// A line the editor says, found by its words in tests.
fn banner(text: String) -> Div {
    let selector = format!("scheduled-banner-{text}");
    div().debug_selector(move || selector).child(text)
}

/// A field in the card: a line under it, lit while it has the keyboard.
fn underlined(
    t: &Theme,
    field: &Entity<TextField>,
    is_wrong: bool,
    window: &Window,
    cx: &App,
) -> Div {
    let line = if is_wrong {
        t.error
    } else if field.read(cx).is_focused(window) {
        t.accent
    } else {
        t.divider
    };
    div()
        .border_b(px(FIELD_LINE))
        .border_color(line)
        .child(field.clone())
}

/// The Repeat choices in the order they are offered.
const REPEATS: [(Mode, &str); 5] = [
    (Mode::Once, "Once"),
    (Mode::Daily, "Daily"),
    (Mode::Weekdays, "Weekdays"),
    (Mode::Weekly, "Weekly"),
    (Mode::Monthly, "Monthly"),
];

/// The "⋯" menu: the advanced choices, Every and Cron.
fn advanced_choices(now: Mode, cx: &mut Context<PromptEditor>) -> Vec<MenuRow> {
    let me = cx.entity().downgrade();
    let row = |label: &str, mode: Mode| {
        let me = me.clone();
        let mut row = MenuRow::new(label, move |_, cx| {
            let _ = me.update(cx, |p, cx| p.repeat(mode, cx));
        });
        row.checked = now == mode;
        row
    };
    vec![row("Every…", Mode::Every), row("Cron", Mode::Cron)]
}

/// The zone's menu: this computer's, the prompt's own, and UTC.
fn zones(editor: &PromptEditor, cx: &mut Context<PromptEditor>) -> Vec<MenuRow> {
    let me = cx.entity().downgrade();
    let now = editor
        .draft
        .form()
        .map(|f| f.schedule.timezone.clone())
        .unwrap_or_default();
    let mut names = vec![form::local_zone()];
    for z in [now.clone(), "UTC".into()] {
        if !z.is_empty() && !names.contains(&z) {
            names.push(z);
        }
    }
    names
        .into_iter()
        .map(|z| {
            let me = me.clone();
            let on = z == now;
            let short = zone_short(&z);
            let label = if short == z {
                z.clone()
            } else {
                format!("{z} ({short})")
            };
            let mut row = MenuRow::new(label, {
                let z = z.clone();
                move |_, cx| {
                    let _ = me.update(cx, |p, cx| {
                        p.draft.change(|f| f.schedule.timezone = z.clone());
                        cx.notify();
                    });
                }
            });
            row.checked = on;
            row
        })
        .collect()
}

/// A zone as a clock says it now (EET, UTC), else its name.
fn zone_short(name: &str) -> String {
    match ahjo_core::zone::named(name) {
        Some(zone) => {
            let now = jiff::Timestamp::now().to_zoned(zone);
            let short = now.strftime("%Z").to_string();
            // A zone with no letters of its own is said by its offset.
            if short.starts_with('+') || short.starts_with('-') {
                format!("UTC{short}")
            } else {
                short
            }
        }
        None => name.to_string(),
    }
}

/// The finder's id for a session on a node.
fn choice_id(node: &str, target: &Target) -> String {
    format!("{node}|{}", target_key(target))
}

/// The node and session a finder's id names.
pub(crate) fn target_of(id: &str) -> Option<(String, Target)> {
    let (node, key) = id.split_once('|')?;
    let (user, name) = key.split_once(':')?;
    Some((
        node.to_string(),
        Target {
            session_name: name.to_string(),
            unix_user: user.to_string(),
        },
    ))
}

pub(crate) fn target_key(t: &Target) -> String {
    format!("{}:{}", t.unix_user, t.session_name)
}

/// A session's name, with its user's when it is not the node's own.
pub(crate) fn target_name(t: &Target) -> String {
    if t.unix_user.is_empty() {
        t.session_name.clone()
    } else {
        format!("{}:{}", t.unix_user, t.session_name)
    }
}

/// A choice pressed or not: a mode, a session, a weekday, a zone, a unit.
/// Pressed is filled, as every chosen option in the app is.
fn toggle(t: &Theme, id: String, label: &str, on: bool) -> gpui::Stateful<Div> {
    kit::option(t, SharedString::from(id), label.to_string(), on)
}

fn unit(
    t: &Theme,
    label: &'static str,
    hours: bool,
    now_hours: bool,
    cx: &mut Context<PromptEditor>,
) -> gpui::Stateful<Div> {
    toggle(t, format!("unit-{label}"), label, hours == now_hours).on_click(cx.listener(
        move |editor, _, _, cx| {
            editor.draft.change(|f| f.schedule.every_hours = hours);
            cx.notify();
        },
    ))
}
