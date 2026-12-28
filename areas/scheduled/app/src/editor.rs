//! How the editor looks: a prompt written, sent to and timed, in a popup
//! beside the slot pressed on the week (a new one) or beside Edit (an
//! existing one), and in the panel, where quick times come first. The same
//! editor for all: one Repeat choice in words, read from
//! the day pressed (AH83 journey 5), with Every and Cron as the advanced
//! choices behind its "⋯", and the repeat read back beside the verb.

use ahjo_app_kit::popup::{self, OpensPopup};
use ahjo_app_kit::theme::{Theme, size, theme};
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_scheduled_contract::{Target, schedule};
use gpui::{AnyElement, Context, Div, MouseButton, SharedString, Window, div, prelude::*, px};

use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::widgets::finder::Choice;

use crate::draft::Said;
use crate::form::{self, Mode, PromptForm, ScheduleForm, WEEKDAYS};
use crate::prompt_editor::{Place, PromptEditor};
use crate::quick::Quick;
use crate::tokens::*;

impl Render for PromptEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.draw(window, cx)
    }
}

impl PromptEditor {
    /// The editor's content, while a form is open: what to say, to whom,
    /// and when, then the schedule read back beside the verb. No title:
    /// it stands beside the time it was opened from.
    pub(crate) fn draw(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx).clone();
        self.keep_quick();
        let Some(form) = self.draft.form().cloned() else {
            return div().into_any_element();
        };
        let busy = self.draft.busy();
        let in_panel = self.place == Place::Panel;
        let body = div()
            // The panel has its own room around what it holds.
            .when(!in_panel, |d| d.p(px(size::PAD)))
            .flex()
            .flex_col()
            .gap(px(EDITOR_GAP))
            .child(
                div()
                    .debug_selector(|| "scheduled-prompt".into())
                    .child(self.fields.prompt.clone()),
            )
            .child(self.targets(&t, &form, cx))
            .when(in_panel, |d| d.child(self.quick_times(&t, cx)))
            .when(!in_panel || self.quick.is_none(), |d| {
                d.child(self.when(&t, &form.schedule, cx))
            });
        let verb = if form.id.is_some() {
            "Save"
        } else if form.copy_of.is_some() {
            "Save copy"
        } else {
            "Schedule"
        };
        let footer = div()
            .when(!in_panel, |d| {
                d.mx(px(size::PAD))
                    .py(px(size::PAD))
                    .border_t_1()
                    .border_color(t.divider)
            })
            .flex()
            .items_center()
            .gap(px(size::PAD))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .child(self.read_back(&t, &form)),
            )
            // A popup is left with Escape; the panel stays, so its draft is
            // let go here.
            .when(in_panel && self.is_held(), |d| {
                d.child(
                    kit::button(&t, "form-cancel", "Cancel", Kind::Quiet)
                        .debug_selector(|| "form-cancel".into())
                        .on_click(cx.listener(|editor, _, _, cx| editor.cancel(cx))),
                )
            })
            .child(
                kit::button(&t, "form-save", verb, Kind::Primary)
                    .debug_selector(|| "form-save".into())
                    .tooltip(kit::tip("Ctrl+Enter"))
                    .when(busy, |b| b.opacity(BUSY))
                    .on_click(cx.listener(|editor, _, _, cx| editor.save(cx))),
            );
        if in_panel {
            return div()
                .debug_selector(|| "scheduled-form".into())
                .flex()
                .flex_col()
                .gap(px(EDITOR_GAP))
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

    /// The footer's words: what the draft has to say (why it was not
    /// saved, a word about it), else the schedule in words, else what it
    /// still needs.
    fn read_back(&self, t: &Theme, form: &PromptForm) -> Div {
        let line = |text: String, colour| {
            let selector = format!("scheduled-banner-{text}");
            div()
                .debug_selector(move || selector)
                .text_color(colour)
                .child(text)
        };
        match self.draft.said().cloned() {
            Some(Said::Error(e)) => return line(e, t.error),
            Some(Said::Note(n)) => return line(n, t.text2),
            None => {}
        }
        match form.schedule.read_back(jiff::Timestamp::now()) {
            Err(why) => line(why.to_string(), t.error),
            Ok(words) => line(words, t.text),
        }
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

    /// The times said in a word, the coming ones only, then Other, which
    /// shows the time, the day and Repeat.
    fn quick_times(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let now = jiff::Zoned::now().with_time_zone(crate::page::local());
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
                Quick::Reset if at.date() == now.date() => format!("When the limit resets, {time}"),
                Quick::Reset => format!("When the limit resets, {}", at.strftime("%a %H:%M")),
            };
            row = row.child(
                toggle(t, quick.id().into(), &label, self.quick == Some(quick))
                    .debug_selector(move || quick.id().into())
                    .on_click(
                        cx.listener(move |editor, _, _, cx| editor.choose_quick(Some(quick), cx)),
                    ),
            );
        }
        row.child(
            toggle(t, "quick-other".into(), "Other", self.quick.is_none())
                .debug_selector(|| "quick-other".into())
                .tooltip(kit::tip("Another time, or again and again"))
                .on_click(cx.listener(|editor, _, _, cx| editor.choose_quick(None, cx))),
        )
    }

    /// When: one Repeat choice in words (Once, Daily, Weekdays, Weekly,
    /// Monthly, read from the day pressed), with Every and Cron as the
    /// advanced choices behind the "⋯"; under it the time and what the
    /// choice needs (Weekly's days, Monthly's day), and the zone, said
    /// quietly, changed from its menu.
    pub(crate) fn when(&self, t: &Theme, s: &ScheduleForm, cx: &mut Context<Self>) -> Div {
        let fields = &self.fields;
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
        // Filled while an advanced choice is on; the row under it says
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

        // In a narrow window the days go on under the time; the zone stays
        // at the right.
        let mut row = div()
            .flex_1()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(TOGGLE_GAP));
        let time = || {
            div()
                .debug_selector(|| "scheduled-time".into())
                .flex_none()
                .w(px(TIME_FIELD))
                .child(fields.time.clone())
        };
        match s.mode {
            // No day was pressed on a week, so the day is asked for too.
            Mode::Once if self.place == Place::Panel => {
                row = row
                    .child(
                        div()
                            .debug_selector(|| "scheduled-date".into())
                            .flex_none()
                            .w(px(DATE_FIELD))
                            .child(fields.date.clone()),
                    )
                    .child(time());
            }
            Mode::Once | Mode::Daily | Mode::Weekdays => row = row.child(time()),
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
                row = row.child(time()).child(days);
            }
            Mode::Every => {
                row = row
                    .child("Every")
                    .child(div().w(px(SHORT_FIELD)).child(fields.every.clone()))
                    .child(unit(t, "minutes", false, s.every_hours, cx))
                    .child(unit(t, "hours", true, s.every_hours, cx));
            }
            Mode::Monthly => {
                row = row
                    .child(time())
                    .child("on day")
                    .child(div().w(px(SHORT_FIELD)).child(fields.day.clone()));
            }
            Mode::Cron => {
                row = row.child(
                    div()
                        .debug_selector(|| "scheduled-cron".into())
                        .flex_1()
                        .child(fields.cron.clone()),
                );
            }
        }
        let mut rest = div().flex_none().flex().items_center().gap(px(TOGGLE_GAP));
        // "Every" counts minutes, which no zone changes.
        if s.mode != Mode::Every {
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
            rest = rest.child(
                kit::button(t, "scheduled-zone", zone_short(&named), Kind::Quiet)
                    .debug_selector(|| "scheduled-zone".into())
                    .tooltip(kit::tip(zone))
                    .on_popup(
                        MouseButton::Left,
                        self.host
                            .menu_from(cx.entity().downgrade(), |editor, _, cx| zones(editor, cx)),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(TOGGLE_GAP))
            .child(repeat)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(TOGGLE_GAP))
                    .child(row)
                    .child(rest),
            )
    }

    /// A Repeat choice made: the form takes its days from the day pressed,
    /// and the fields it shows follow.
    pub(crate) fn repeat(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.draft.change(|f| f.schedule.choose(mode));
        if let Some(f) = self.draft.form() {
            let pairs = [
                (self.fields.day.clone(), f.schedule.day_of_month.to_string()),
                (self.fields.cron.clone(), f.schedule.cron.clone()),
            ];
            for (field, text) in pairs {
                field.update(cx, |f, cx| f.set(&text, false, cx));
            }
        }
        cx.notify();
    }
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
