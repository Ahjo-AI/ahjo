//! The quota at the foot of the Sessions rail: each harness's weekly
//! quota left, the five hours instead while they are spent, read from the
//! serving node when the app first reaches it and again when the pointer
//! rests on it and the reading is older than [`STALE`]. The arrow reads just one
//! provider. The tip says each window, agy's accounts and the reading's age.

use super::page::Terminals;
use crate::theme::{Theme, size};
use ahjo_app_kit::{clock, widgets::kit};
use ahjo_core::NodeId;
use ahjo_harness_contract::quota::{Quota, Quotas, ShowQuota, Window};
use gpui::{
    Animation, AnimationExt, AnyElement, Context, InteractiveElement, ParentElement, PathBuilder,
    SharedString, Styled, canvas, div, point, prelude::*, px,
};
use std::time::{Duration, Instant, SystemTime};

/// A reading older than this is read again when the pointer rests on it.
pub const STALE: Duration = Duration::from_secs(15 * 60);
/// Under this percent left, the quota draws in the colour of what needs
/// the user.
const LOW: f64 = 10.0;

#[derive(Default)]
pub struct QuotaState {
    /// The last answer, and when it came.
    read: Option<(Result<Quotas, String>, Instant)>,
    reading: bool,
    pending: Vec<String>,
    confirmed: std::collections::HashMap<String, Instant>,
}

impl QuotaState {
    fn stale(&self) -> bool {
        self.pending.is_empty()
            && !self.reading
            && self
                .read
                .as_ref()
                .is_none_or(|(_, at)| at.elapsed() >= STALE)
    }

    fn finish(&mut self, provider: Option<&str>, answer: Result<Quotas, String>) -> bool {
        let Some((Ok(previous), at)) = &mut self.read else {
            self.read = Some((answer, Instant::now()));
            return false;
        };
        match (provider, answer) {
            (None, Ok(mut all)) => {
                for new in &mut all.harnesses {
                    if let Some(old) = previous.harnesses.iter().find(|h| h.harness == new.harness)
                    {
                        preserve(old, new);
                    }
                }
                self.read = Some((Ok(all), Instant::now()));
            }
            (None, Err(error)) => {
                for old in &mut previous.harnesses {
                    old.error = Some(error.clone());
                }
                *at = Instant::now();
            }
            (Some(name), answer) => {
                if let Some(old) = previous.harnesses.iter_mut().find(|h| h.harness == name) {
                    match answer.and_then(|all| {
                        all.harnesses
                            .into_iter()
                            .find(|h| h.harness == name)
                            .ok_or_else(|| "No reading returned".to_string())
                    }) {
                        Ok(mut new) => {
                            preserve(old, &mut new);
                            *old = new;
                        }
                        Err(error) => old.error = Some(error),
                    }
                    return old.error.is_none();
                }
            }
        }
        false
    }
}

fn preserve(old: &Quota, new: &mut Quota) {
    if let Some(error) = new.error.take() {
        *new = old.clone();
        new.error = Some(error);
    }
}

impl Terminals {
    /// Reads the quota from the serving node unless a reading is fresh or
    /// on its way.
    pub(super) fn read_quota(&mut self, cx: &mut Context<Self>) {
        if !self.quota.stale() {
            return;
        }
        self.request_quota(None, cx);
    }

    fn request_quota(&mut self, refresh: Option<String>, cx: &mut Context<Self>) {
        if self.quota.reading
            || refresh
                .as_ref()
                .is_some_and(|name| self.quota.pending.contains(name))
        {
            return;
        }
        let Some(node) = self.host.nodes(cx).first().map(|n| n.id.0.clone()) else {
            return;
        };
        if let Some(name) = &refresh {
            self.quota.pending.push(name.clone());
            self.quota.confirmed.remove(name);
        } else {
            self.quota.reading = true;
        }
        cx.notify();
        let task = self.host.call(
            NodeId(node),
            ShowQuota {
                refresh: refresh.clone(),
            },
            cx,
        );
        cx.spawn(async move |page, cx| {
            let answer = task.await;
            let completed = Instant::now();
            let confirmed = page.update(cx, |page, cx| {
                let answer = answer.map_err(|e| e.message);
                if let Err(e) = &answer {
                    log::warn!("the quota did not read: {e}");
                }
                let success = page.quota.finish(refresh.as_deref(), answer);
                if let Some(name) = &refresh {
                    page.quota.pending.retain(|n| n != name);
                    if success {
                        page.quota.confirmed.insert(name.clone(), completed);
                    }
                } else {
                    page.quota.reading = false;
                }
                cx.notify();
                success
            });
            if let (Ok(true), Some(name)) = (confirmed, refresh) {
                cx.background_executor()
                    .timer(Duration::from_millis(1250))
                    .await;
                let _ = page.update(cx, |page, cx| {
                    if page.quota.confirmed.get(&name) == Some(&completed) {
                        page.quota.confirmed.remove(&name);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The rail's foot: a line per harness, or nothing before the first
    /// reading and when the node reads no harness.
    pub(super) fn quota_foot(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (read, _) = self.quota.read.as_ref()?;
        let now = unix_now();
        let rows: Vec<AnyElement> = match read {
            Ok(q) if q.harnesses.is_empty() => return None,
            Ok(q) => q
                .harnesses
                .iter()
                .map(|h| {
                    let name = h.harness.clone();
                    let busy = self.quota.reading || self.quota.pending.contains(&name);
                    let checked = self.quota.confirmed.contains_key(&name);
                    let label = format!("Refresh {}", provider(h));
                    let id = SharedString::from(label.clone());
                    let accent = t.accent;
                    let arrow = kit::button(t, id.clone(), "", kit::Kind::Quiet)
                        .px_0()
                        .size(px(size::QUOTA_REFRESH))
                        .tooltip(kit::tip(label))
                        .when(busy, |b| {
                            b.bg(t.divider).child(div().with_animation(
                                id,
                                Animation::new(Duration::from_millis(950)).repeat(),
                                move |d, delta| d.child(refresh_mark(accent, delta, false)),
                            ))
                        })
                        .when(!busy, |b| {
                            b.child(refresh_mark(
                                if checked { t.done } else { t.text2 },
                                0.,
                                checked,
                            ))
                            .on_click(cx.listener(
                                move |page, _, _, cx| page.request_quota(Some(name.clone()), cx),
                            ))
                        });
                    row(t, h, now).child(arrow).into_any_element()
                })
                .collect(),
            Err(e) => vec![
                div()
                    .text_size(px(size::NOTE))
                    .text_color(t.dim)
                    .child(format!("Quota not read: {e}"))
                    .into_any_element(),
            ],
        };
        let tip = self.quota_tip(now);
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
                        page.read_quota(cx);
                    }
                }))
                .tooltip(ahjo_app_kit::widgets::kit::tip(tip))
                .into_any_element(),
        )
    }

    /// Every window with its reset, agy's accounts one by one, and how old
    /// the reading is, in the app's mono face so the columns line up.
    fn quota_tip(&self, now: i64) -> String {
        let Some((read, _)) = &self.quota.read else {
            return String::new();
        };
        let mut lines = vec![];
        match read {
            Err(e) => lines.push(format!("The quota did not read: {e}")),
            Ok(q) => {
                for (n, h) in q.harnesses.iter().enumerate() {
                    if n > 0 {
                        lines.push(String::new());
                    }
                    tip_lines(&mut lines, h, now);
                }
            }
        }
        if self.quota.reading {
            lines.push(String::new());
            lines.push("Reading again…".into());
        }
        lines.join("\n")
    }
}

fn tip_lines(lines: &mut Vec<String>, h: &Quota, now: i64) {
    let ms = minute_ms;
    let window = |label: &str, w: &Window| match w.resets_at {
        Some(at) => format!(
            "{label:<10}{:>4} left, full {}",
            percent(w.left),
            clock::ahead(ms(at), ms(now))
        ),
        None => format!("{label:<10}{:>4} left", percent(w.left)),
    };
    let age = h
        .read_at
        .map(|at| format!(", read {}", clock::ago(now.saturating_sub(at))))
        .unwrap_or_default();
    lines.push(format!("{}{age}", h.harness));
    if let Some(e) = &h.error {
        lines.push(e.clone());
    }
    if let Some(w) = &h.week {
        lines.push(window(
            if h.accounts.is_empty() {
                "week"
            } else {
                "week, all"
            },
            w,
        ));
    }
    if let Some(w) = &h.five_hours {
        lines.push(window("5 hours", w));
    }
    for a in &h.accounts {
        // An account kept for one use says so instead of its reset: it is
        // not counted, and the line stays within the tip.
        lines.push(match (&a.week, &a.error, &a.kept_for) {
            (Some(w), _, Some(use_)) => {
                format!("{:<10}{:>4} left, kept for {use_}", a.name, percent(w.left))
            }
            (Some(w), _, None) => window(&a.name, w),
            (None, Some(e), _) => format!("{:<10}{e}", a.name),
            (None, None, _) => format!("{:<10}not read", a.name),
        });
    }
}

fn provider(h: &Quota) -> &str {
    match h.harness.as_str() {
        "claude" => "Claude",
        "openai" => "OpenAI",
        "codex" => "Codex",
        other => other,
    }
}

fn row(t: &Theme, h: &Quota, now: i64) -> gpui::Div {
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
    let Some((w, five)) = h.binding() else {
        return line
            .child(name)
            .child(div().text_color(t.dim).child("not read"));
    };
    let stale = h.error.is_some();
    if five && !stale {
        let back = w
            .resets_at
            .map(|at| format!("5h · back {}", clock::hhmm(minute_ms(at))))
            .unwrap_or_else(|| "5h spent".into());
        return line
            .child(name)
            .child(div().text_color(t.needs).child(back));
    }
    let low = w.left < LOW;
    let day = if stale {
        "stale".into()
    } else {
        w.resets_at
            .map(|at| clock::day(minute_ms(at), minute_ms(now)))
            .unwrap_or_default()
    };
    line.child(dial(t, w.left))
        .child(
            div()
                .w(px(34.))
                .text_right()
                .text_color(if stale {
                    t.error
                } else if low {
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
                .text_color(if stale { t.error } else { t.text2 })
                .child(day),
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

fn dial(t: &Theme, left: f64) -> impl IntoElement {
    let (track, ink) = (t.divider, if left < LOW { t.needs } else { t.chart });
    canvas(
        |_, _, _| (),
        ahjo_app_kit::widgets::boundary::paint(
            move |b: gpui::Bounds<gpui::Pixels>, _: (), window, _| {
                let c = b.center();
                let radius = b.size.width * 0.4;
                for (portion, color) in [(1., track), ((left / 100.).clamp(0., 1.) as f32, ink)] {
                    if portion == 0. {
                        continue;
                    }
                    let mut p = PathBuilder::stroke(px(3.));
                    p.move_to(point(c.x, c.y - radius));
                    for i in 1..=48 {
                        let angle = std::f32::consts::TAU * portion * (i as f32 / 48.);
                        p.line_to(point(
                            c.x + radius * angle.sin(),
                            c.y - radius * angle.cos(),
                        ));
                    }
                    if let Ok(path) = p.build() {
                        window.paint_path(path, color);
                    }
                }
            },
        ),
    )
    .size(px(size::QUOTA_DIAL))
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
    use ahjo_harness_contract::quota::Account;

    #[test]
    fn a_reading_is_read_again_only_once_stale_and_not_while_one_is_on_its_way() {
        let mut state = QuotaState::default();
        assert!(state.stale(), "never read");
        state.read = Some((Ok(Quotas::default()), Instant::now()));
        assert!(!state.stale(), "just read");
        state.read = Some((Ok(Quotas::default()), Instant::now() - STALE));
        assert!(state.stale());
        state.reading = true;
        assert!(!state.stale(), "a reading on its way");
    }

    #[test]
    fn the_tip_says_an_error_and_an_account_kept_for_another_use() {
        let week = Some(Window {
            left: 50.,
            resets_at: None,
        });
        let mut lines = vec![];
        tip_lines(
            &mut lines,
            &Quota {
                harness: "agy".into(),
                week,
                accounts: vec![
                    Account {
                        name: "tavern".into(),
                        week,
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
            0,
        );
        assert_eq!(
            lines,
            [
                "agy",
                "week, all  50% left",
                "tavern     50% left, kept for tavern",
                "two       timed out",
            ]
        );
    }

    #[test]
    fn independent_replies_keep_order_and_the_last_good_reading_after_failure() {
        let plan = |name: &str, left| Quota {
            harness: name.into(),
            week: Some(Window {
                left,
                resets_at: None,
            }),
            ..Quota::default()
        };
        let mut state = QuotaState::default();
        let start = vec![plan("claude", 6.), plan("openai", 48.), plan("agy", 71.)];
        state.finish(
            None,
            Ok(Quotas {
                harnesses: start.clone(),
            }),
        );
        assert!(state.finish(
            Some("agy"),
            Ok(Quotas {
                harnesses: vec![plan("agy", 65.)]
            })
        ));
        assert!(!state.finish(
            Some("openai"),
            Ok(Quotas {
                harnesses: vec![Quota {
                    harness: "openai".into(),
                    error: Some("offline".into()),
                    ..Quota::default()
                }]
            })
        ));
        let rows = &state.read.as_ref().unwrap().0.as_ref().unwrap().harnesses;
        assert_eq!(rows[0], start[0]);
        assert_eq!(rows[1].week, start[1].week);
        assert_eq!(rows[1].error.as_deref(), Some("offline"));
        assert_eq!(rows[2], plan("agy", 65.));
        assert!(state.finish(
            Some("openai"),
            Ok(Quotas {
                harnesses: vec![plan("openai", 40.)]
            })
        ));
        assert_eq!(
            state.read.unwrap().0.unwrap().harnesses[1],
            plan("openai", 40.)
        );
    }
}
