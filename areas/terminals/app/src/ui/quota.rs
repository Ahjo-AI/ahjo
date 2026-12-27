//! The quota at the foot of the Sessions rail: a row per provider with its
//! weekly quota left, the five hours instead while they are spent. The last
//! readings show at once ([`crate::store::quota`]); each row is read again
//! alone, when the link opens or the pointer comes to the foot and it is
//! due, or by its arrow. A row's tip, beside the rail, says each window,
//! agy's accounts, the reading's age and why the last ask failed.

use super::page::Terminals;
use crate::store::quota::{Kept, QuotaState, Row};
use crate::theme::{Theme, size};
use ahjo_app_kit::{Host, clock, widgets::kit};
use ahjo_core::NodeId;
use ahjo_harness_contract::quota::{Quota, ShowQuota, Window};
use gpui::{
    Animation, AnimationExt, AnyElement, App, Context, InteractiveElement, ParentElement,
    PathBuilder, SharedString, Styled, Task, canvas, div, point, prelude::*, px,
};
use std::time::{Duration, SystemTime};

/// Under this percent left, the quota draws in the colour of what needs
/// the user.
const LOW: f64 = 10.0;
/// A reading older than this, in seconds, says its age on its row. An agy
/// account rests three hours between its readings (`agy-account`).
const OLD: i64 = 60 * 60;
const OLD_AGY: i64 = 4 * 60 * 60;
/// How long the pointer rests on a row before its tip shows.
const TIP_AFTER: Duration = Duration::from_millis(400);

/// The app's section for the readings. Its own, not the Sessions page's: an
/// app that does not know them must still read that page's settings, and
/// readings that do not decode cost only themselves.
const SECTION: &str = "quotas";

pub(super) fn kept(host: &Host, cx: &App) -> QuotaState {
    let kept = host.for_page(SECTION, &[]).setting::<Kept>(cx);
    QuotaState::new(kept.unwrap_or_else(|e| {
        log::warn!("the kept quota readings did not read: {}", e.message);
        Kept::default()
    }))
}

/// The row the pointer is on; its tip shows once it has rested there.
pub struct Pointed {
    provider: String,
    tip: bool,
    _rest: Task<()>,
}

impl Terminals {
    /// Reads the quotas that are due from the serving node; `opened` when
    /// its link just opened.
    pub(super) fn read_quota(&mut self, opened: bool, cx: &mut Context<Self>) {
        let Some(node) = self.host.nodes(cx).first().map(|n| n.id.0.clone()) else {
            return;
        };
        self.quota.of(&node);
        for provider in self.quota.due(unix_now(), opened) {
            self.request_quota(provider, false, cx);
        }
    }

    /// Asks for `provider`, or which there are; `pressed` by its arrow, which then shows
    /// a check for a moment.
    fn request_quota(&mut self, provider: Option<String>, pressed: bool, cx: &mut Context<Self>) {
        let Some(node) = self.host.nodes(cx).first().map(|n| n.id.0.clone()) else {
            return;
        };
        self.quota.of(&node);
        if !self.quota.start(provider.as_deref()) {
            return;
        }
        cx.notify();
        let ask = ShowQuota {
            refresh: provider.clone(),
            pressed,
            names: provider.is_none(),
        };
        let task = self.host.call(NodeId(node.clone()), ask, cx);
        cx.spawn(async move |page, cx| {
            let listing = provider.is_none();
            let answer = task.await.map_err(|e| match e.code.as_str() {
                // Its words say already what the node could not read.
                "area_closed" => e.message,
                _ if listing => format!("Quotas not read: {}", e.message),
                _ => e.message,
            });
            let read = page.update(cx, |page, cx| {
                if !page.quota.is_of(&node) {
                    return false;
                }
                if let Err(e) = &answer {
                    log::warn!("the quota did not read: {e}");
                }
                let before = page.quota.kept();
                let name = provider.as_deref();
                let named = name.is_none() && answer.is_ok();
                let read = page.quota.finish(name, answer, unix_now());
                if let Some(row) = name.and_then(|n| page.quota.row(n)) {
                    row.confirmed = read && pressed;
                }
                let kept = page.quota.kept();
                if kept != before
                    && let Err(e) = page.host.for_page(SECTION, &[]).set_setting(&kept, cx)
                {
                    log::warn!("the quota readings were not kept: {}", e.message);
                }
                if named {
                    page.read_quota(false, cx);
                }
                cx.notify();
                read && pressed
            });
            if let (Ok(true), Some(name)) = (read, provider) {
                cx.background_executor()
                    .timer(Duration::from_millis(1250))
                    .await;
                let _ = page.update(cx, |page, cx| {
                    if let Some(row) = page.quota.row(&name) {
                        row.confirmed = false;
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The rail's foot, or nothing before the first ask and when the node
    /// reads no provider.
    pub(super) fn quota_foot(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let now = unix_now();
        let quota = &self.quota;
        let rows: Vec<AnyElement> = if !quota.rows.is_empty() {
            (quota.rows.iter())
                .map(|r| self.quota_row(t, r, now, cx))
                .collect()
        } else {
            let words = match (&quota.failed, quota.listing) {
                (_, true) => "Reading quotas…".to_string(),
                (Some(f), _) => f.why.clone(),
                (None, false) => return None,
            };
            let arrow = arrow(t, "Refresh quotas", quota.listing, false)
                .when(!quota.listing, |b| {
                    b.on_click(cx.listener(|page, _, _, cx| page.request_quota(None, false, cx)))
                });
            let line = div()
                .flex()
                .items_center()
                .gap(px(5.))
                .text_size(px(size::NOTE))
                .text_color(t.dim)
                .child(div().flex_1().min_w_0().child(words))
                .child(arrow);
            vec![line.into_any_element()]
        };
        Some(
            div()
                .id("rail-quota")
                .debug_selector(|| "rail-quota".into())
                .flex_none()
                .border_t_1()
                .border_color(t.divider)
                .px(px(size::ROW_PAD))
                .py(px(6.))
                .children(rows)
                .on_hover(cx.listener(|page, hovered: &bool, _, cx| {
                    if *hovered {
                        page.read_quota(false, cx);
                    }
                }))
                .into_any_element(),
        )
    }

    fn quota_row(&self, t: &Theme, r: &Row, now: i64, cx: &mut Context<Self>) -> AnyElement {
        let name = r.quota.harness.clone();
        let label = format!("Refresh {}", provider(&r.quota));
        let arrow = arrow(t, label, r.reading, r.confirmed).when(!r.reading, |b| {
            let name = name.clone();
            b.on_click(
                cx.listener(move |page, _, _, cx| page.request_quota(Some(name.clone()), true, cx)),
            )
        });
        let tip = (self.quota_tip.as_ref()).is_some_and(|p| p.tip && p.provider == name);
        row(t, r, now)
            .id(SharedString::from(format!("quota-{name}")))
            .relative()
            .child(arrow)
            .when(tip, |d| {
                d.child(kit::side_tip(t, tip_lines(r, now).join("\n")))
            })
            .on_hover(cx.listener(move |page, hovered: &bool, _, cx| {
                page.point_at_quota(&name, *hovered, cx)
            }))
            .into_any_element()
    }

    /// The pointer came to `name`'s row or left it.
    fn point_at_quota(&mut self, name: &str, here: bool, cx: &mut Context<Self>) {
        if !here {
            if (self.quota_tip.as_ref()).is_some_and(|p| p.provider == name) {
                self.quota_tip = None;
                cx.notify();
            }
            return;
        }
        let rest = cx.spawn(async move |page, cx| {
            cx.background_executor().timer(TIP_AFTER).await;
            let _ = page.update(cx, |page, cx| {
                if let Some(pointed) = &mut page.quota_tip {
                    pointed.tip = true;
                    cx.notify();
                }
            });
        });
        self.quota_tip = Some(Pointed {
            provider: name.to_string(),
            tip: false,
            _rest: rest,
        });
    }
}

/// A refresh arrow: turning while `busy`, a check once `checked`.
fn arrow(
    t: &Theme,
    label: impl Into<SharedString>,
    busy: bool,
    checked: bool,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = label.into();
    let accent = t.accent;
    let arrow = kit::button(t, id.clone(), "", kit::Kind::Quiet)
        .debug_selector({
            let id = id.clone();
            move || id.to_string()
        })
        .px_0()
        .size(px(size::QUOTA_REFRESH));
    if busy {
        return arrow.bg(t.divider).child(div().with_animation(
            id,
            Animation::new(Duration::from_millis(950)).repeat(),
            move |d, delta| d.child(refresh_mark(accent, delta, false)),
        ));
    }
    let ink = if checked { t.done } else { t.text2 };
    arrow.child(refresh_mark(ink, 0., checked))
}

/// Every window with its reset, agy's accounts one by one, how old the
/// reading is and why the last ask failed, in the app's mono face so the
/// columns line up.
fn tip_lines(r: &Row, now: i64) -> Vec<String> {
    let h = &r.quota;
    let mut lines = vec![];
    let ms = minute_ms;
    let ago = |at: i64| clock::ago(now.saturating_sub(at));
    // An account says when it had that much left: "80% left 2 h ago".
    let left = |label: &str, w: &Window, read: Option<i64>| {
        let when = read.map(|at| format!(" {}", ago(at))).unwrap_or_default();
        format!("{label:<10}{:>4} left{when}", percent(w.left))
    };
    let window = |label: &str, w: &Window, read: Option<i64>| {
        let left = left(label, w, read);
        match w.resets_at {
            Some(at) => format!("{left}, full {}", clock::ahead(ms(at), ms(now))),
            None => left,
        }
    };
    // The source's own time where it gives one: Codex says what its last
    // run saw, however lately the app asked.
    let age = match h.read_at.or((r.at > 0).then_some(r.at)) {
        // Each account says its own.
        _ if h.accounts.iter().any(|a| a.read_at.is_some()) => String::new(),
        Some(at) => format!(", read {}", ago(at)),
        None => ", not read yet".into(),
    };
    lines.push(format!("{}{age}", provider(h)));
    if let Some(f) = &r.failed {
        let when = clock::ago(now.saturating_sub(f.at));
        lines.push(format!("Failed {when}: {}", f.why));
    }
    if let Some(w) = &h.week {
        lines.push(window(
            if h.accounts.is_empty() {
                "week"
            } else {
                "week, all"
            },
            w,
            None,
        ));
    }
    if let Some(w) = &h.five_hours {
        lines.push(window("5 hours", w, None));
    }
    for a in &h.accounts {
        // An account kept for one use says so instead of its reset: it is
        // not counted, and the line stays within the tip.
        lines.push(match (&a.week, &a.error, &a.kept_for) {
            (Some(w), _, Some(use_)) => {
                format!("{}, kept for {use_}", left(&a.name, w, a.read_at))
            }
            (Some(w), _, None) => window(&a.name, w, a.read_at),
            (None, Some(e), _) => format!("{:<10}{e}", a.name),
            (None, None, _) => format!("{:<10}not read", a.name),
        });
    }
    if r.reading {
        lines.push("Reading again…".into());
    }
    lines
}

fn provider(h: &Quota) -> &str {
    match h.harness.as_str() {
        "claude" => "Claude",
        "openai" => "OpenAI",
        "codex" => "Codex",
        "grok" => "Grok",
        other => other,
    }
}

fn old_after(h: &Quota) -> i64 {
    if h.harness == "agy" { OLD_AGY } else { OLD }
}

fn row(t: &Theme, r: &Row, now: i64) -> gpui::Div {
    let h = &r.quota;
    let name = div()
        .flex_1()
        .text_color(t.text)
        .child(provider(h).to_owned());
    let line = div()
        .h(px(size::QUOTA_ROW))
        .flex()
        .items_center()
        .gap(px(5.))
        .text_size(px(size::NOTE));
    let failed = r.failed.is_some();
    let Some((w, five)) = h.binding() else {
        let (ink, words) = match (failed, r.reading) {
            (_, true) => (t.dim, "reading…"),
            (true, _) => (t.error, "failed"),
            _ => (t.dim, "not read"),
        };
        return line.child(name).child(div().text_color(ink).child(words));
    };
    // The source's own time where it gives one: Codex says what its last run
    // saw. A window that has filled since says nothing of now either.
    let age = now.saturating_sub(h.read_at.unwrap_or(r.at));
    let filled = w.resets_at.is_some_and(|at| at <= now);
    // A spent window stays spent until it fills, however long ago it was read.
    let spent = w.left <= 0. && w.resets_at.is_some() && !filled;
    let old = filled || (age >= old_after(h) && !spent);
    if five && w.left <= 0. && !failed && !old {
        let back = w
            .resets_at
            .map(|at| format!("5h · back {}", clock::hhmm(minute_ms(at))))
            .unwrap_or_else(|| "5h spent".into());
        return line
            .child(name)
            .child(div().text_color(t.needs).child(back));
    }
    // What stands beside the name: a failure, else how old an old reading
    // is, else when the window fills.
    let (ink, words) = if failed {
        (t.error, "failed".to_string())
    } else if old {
        (t.text2, clock::ago(age))
    } else {
        let day = w.resets_at.map(|at| match five {
            true => clock::hhmm(minute_ms(at)),
            false => clock::day(minute_ms(at), minute_ms(now)),
        });
        let words = [five.then(|| "5h".to_string()), day];
        let words: Vec<String> = words.into_iter().flatten().collect();
        (t.text2, words.join(" · "))
    };
    line.child(dial(t, w.left))
        .child(
            div()
                .w(px(34.))
                .text_right()
                .text_color(if failed || old {
                    t.dim
                } else if w.left < LOW {
                    t.needs
                } else {
                    t.text
                })
                .child(percent(w.left)),
        )
        .child(name)
        .child(
            div()
                .text_size(px(size::SMALL))
                .text_color(ink)
                .child(words),
        )
}

fn refresh_mark(ink: gpui::Hsla, turn: f32, checked: bool) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        ahjo_app_kit::widgets::boundary::paint(
            move |b: gpui::Bounds<gpui::Pixels>, _: (), window, _| {
                let center = b.center();
                let (sin, cos) = (turn * std::f32::consts::TAU).sin_cos();
                let at = |x: f32, y: f32| {
                    point(
                        center.x + px(x * cos - y * sin),
                        center.y + px(x * sin + y * cos),
                    )
                };
                let mut path = PathBuilder::stroke(px(1.5));
                if checked {
                    path.move_to(at(-6., 0.));
                    path.line_to(at(-2., 4.));
                    path.line_to(at(6., -5.));
                } else {
                    path.move_to(at(5.2, 3.));
                    for i in 1..=40 {
                        let a = (30. + 300. * i as f32 / 40.).to_radians();
                        path.line_to(at(6. * a.cos(), 6. * a.sin()));
                    }
                    path.move_to(at(5.5, -7.));
                    path.line_to(at(5.5, -2.5));
                    path.line_to(at(1., -2.5));
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, ink);
                }
            },
        ),
    )
    .size(px(16.))
}

fn dial(t: &Theme, left: f64) -> impl IntoElement + use<> {
    let ink = if left < LOW { t.needs } else { t.chart };
    ahjo_app_kit::widgets::dial::ring(t, size::QUOTA_DIAL, (left / 100.) as f32, ink)
}

/// A moment in Unix seconds as Unix ms at its nearest minute: a window
/// filling at 16:59:59 says 17:00.
fn minute_ms(secs: i64) -> u64 {
    ((secs.max(0) as u64 + 30) / 60) * 60 * 1000
}

fn percent(left: f64) -> String {
    format!("{}%", left.round() as i64)
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::quota::Failed;
    use ahjo_harness_contract::quota::Account;

    #[test]
    fn the_tip_says_a_failure_and_an_account_kept_for_another_use() {
        let week = Some(Window {
            left: 50.,
            resets_at: None,
        });
        let row = Row {
            quota: Quota {
                harness: "agy".into(),
                week,
                accounts: vec![
                    Account {
                        name: "tavern".into(),
                        week,
                        read_at: Some(1_000 - 7_200),
                        kept_for: Some("tavern".into()),
                        error: None,
                    },
                    Account {
                        name: "two".into(),
                        error: Some("timed out".into()),
                        ..Account::default()
                    },
                ],
                ..Quota::default()
            },
            at: 1_000,
            failed: Some(Failed {
                why: "offline".into(),
                at: 1_000,
            }),
            ..Row::default()
        };
        assert_eq!(
            tip_lines(&row, 1_000),
            [
                "agy",
                "Failed just now: offline",
                "week, all  50% left",
                "tavern     50% left 2 h ago, kept for tavern",
                "two       timed out",
            ]
        );
    }
}
