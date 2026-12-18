//! The machine's software in the Machine page's column: its entry, a few
//! lines from `software_show`, and the whole reading in a card beside it.
//! The reading is asked for as the page comes forward and again once it
//! has stood [`crate::software_store::FRESH`]; the node reuses one up to an hour old.

use crate::page::HostPage;
use crate::software_store::NodeSoftware;
use ahjo_app_kit::{
    clock::hhmm,
    hub::now_ms,
    popup::{self, CardAct},
    theme::{Theme, size, theme},
    widgets::kit,
};
use ahjo_core::NodeId;
use ahjo_host_contract::software::{Probed, SoftwareShow, SoftwareShown, SoftwareToolKind};
use gpui::{AnyElement, Context, Div, Hsla, SharedString, div, prelude::*, px};

/// The card's width.
pub(crate) const CARD_W: f32 = 720.;
/// A row's name column.
const NAME_W: f32 = 200.;

impl HostPage {
    /// Asks a node for its software when it has none or it has stood
    /// [`crate::software_store::FRESH`]; `fresh` asks the node to read it
    /// again now, rather than answer with the reading it kept.
    pub(crate) fn read_software(&mut self, node: &str, fresh: bool, cx: &mut Context<Self>) {
        let now = now_ms();
        let state = self.software.entry(node.to_owned()).or_default();
        if state.reading || !(fresh || state.stale(now)) {
            return;
        }
        state.reading = true;
        state.asked_at = now;
        let at = node.to_owned();
        let asked = self.host.call::<SoftwareShow>(
            NodeId(at.clone()),
            SoftwareShow {
                fresh: fresh.then_some(true),
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |s, cx| {
                let state = s.software.entry(at).or_default();
                state.reading = false;
                match answer {
                    Ok(shown) => {
                        state.shown = Some(shown);
                        state.error = None;
                    }
                    Err(e) => state.error = Some(e.message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The whole reading, for the card the column's entry opens.
    pub(crate) fn software_card(&self, node: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = theme(cx).clone();
        let state = self.software.get(node)?;
        let body = div().flex().flex_col().gap(px(size::HEAD_PAD));
        let body = match &state.shown {
            Some(s) => body
                .children(s.fresh_refused.as_ref().map(|why| {
                    kit::note(&t, format!("Not read again: {why}"), None)
                        .debug_selector(|| "machine-software-refused".into())
                }))
                .children(parts(&t, s, state)),
            None => {
                let words = match &state.error {
                    Some(e) => format!("The software could not be read: {e}"),
                    None => "Reading the software…".into(),
                };
                body.child(kit::note(&t, words, None))
            }
        };
        let head = div().text_size(px(size::TEXT)).child("Software");
        // Read again now, rather than when the reading has stood.
        let page = cx.entity().downgrade();
        let at = node.to_owned();
        let again = CardAct::new("machine-software-again", "Read again", move |_, cx| {
            let _ = page.update(cx, |page, cx| page.read_software(&at, true, cx));
        })
        .key('r')
        .waiting(state.reading);
        Some(
            popup::card(
                &t,
                "machine-software-card",
                &self.card_focus,
                head,
                body,
                None,
                vec![again],
            )
            .debug_selector(|| "machine-software-card".into())
            .w(px(CARD_W))
            .text_color(t.text)
            .into_any_element(),
        )
    }
}

/// A boot check finding: what is wrong, as the column says it, over the
/// report's line in full, its paths wrapped rather than cut. From a node
/// that gives no few words, the line alone.
fn boot_finding(t: &Theme, says: &str, line: &str) -> Div {
    let selector = format!("machine-software-boot-{says}");
    div()
        .flex()
        .flex_col()
        .child(row(t, t.needs, "Boot check", says.to_owned(), None))
        .when(says != line, |d| {
            d.child(
                div()
                    .pl(px(size::DOT + 2. * size::HEAD_GAP + NAME_W))
                    .pb(px(size::HEAD_GAP))
                    .text_size(px(size::NOTE))
                    .text_color(t.dim)
                    .child(line.to_owned()),
            )
        })
        .debug_selector(move || selector)
}

/// A row: a dot, a name, what it is, and how it stands on the right.
fn row(t: &Theme, dot: Hsla, name: &str, what: String, stands: Option<(String, Hsla)>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(size::HEAD_GAP))
        .min_h(px(size::ROW - 6.))
        .text_size(px(size::NOTE))
        .child(kit::state_dot(dot))
        .child(
            div()
                .w(px(NAME_W))
                .flex_none()
                .truncate()
                .text_color(t.text)
                .child(name.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(t.text2)
                .child(what),
        )
        .children(stands.map(|(words, c)| div().flex_none().text_color(c).child(words)))
}

fn part(t: &Theme, title: impl Into<SharedString>, rows: Vec<Div>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(size::POPUP_GAP))
        .child(kit::label(t, title))
        .children(rows)
}

fn unread(t: &Theme, why: &str) -> Vec<Div> {
    vec![kit::note(t, format!("Not read: {why}"), Some(t.dim))]
}

fn parts(t: &Theme, s: &SoftwareShown, state: &NodeSoftware) -> Vec<Div> {
    let mut out = vec![];
    let mut look = vec![];
    if let Probed::Read(check) = &s.boot_check {
        for (says, line) in check.said() {
            look.push(boot_finding(t, says, line));
        }
    }
    if s.ubuntu.is_restart_needed {
        let what = match s.ubuntu.restart_for.as_slice() {
            [] => "the system asks for it".to_string(),
            some => format!("for {}", some.join(", ")),
        };
        look.push(row(t, t.needs, "Restart", what, None));
    }
    for c in &s.shadowed {
        look.push(row(
            t,
            t.needs,
            &c.name,
            format!(
                "{} {} runs before {} {}",
                c.first.path, c.first.version, c.newer.path, c.newer.version
            ),
            Some(("older first".into(), t.needs)),
        ));
    }
    for c in &s.not_compared {
        look.push(row(
            t,
            t.dim,
            &c.name,
            format!("{}: {}", c.first, c.reason),
            Some(("not compared".into(), t.dim)),
        ));
    }
    if !look.is_empty() {
        out.push(part(t, "Needs a look", look));
    }
    let mut ubuntu = vec![];
    if let Some(kernel) = &s.ubuntu.kernel {
        ubuntu.push(row(t, t.done, "Kernel", kernel.clone(), None));
    }
    match &s.ubuntu.updates {
        Probed::Read(apt) if apt.packages.is_empty() => {
            ubuntu.push(row(t, t.done, "Packages", "none behind".into(), None));
        }
        Probed::Read(apt) => {
            for p in &apt.packages {
                let (dot, stands) = if p.is_security {
                    (t.needs, Some(("security".into(), t.needs)))
                } else {
                    (t.dim, None)
                };
                ubuntu.push(row(
                    t,
                    dot,
                    &p.package,
                    format!("{} → {}", p.installed, p.available),
                    stands,
                ));
            }
        }
        Probed::NotRead(why) => ubuntu.extend(unread(t, why)),
    }
    out.push(part(t, "Ubuntu", ubuntu));
    let brew = match &s.homebrew {
        Probed::Read(b) if b.formulae.is_empty() => {
            vec![row(t, t.done, "Formulae", "none outdated".into(), None)]
        }
        Probed::Read(b) => b
            .formulae
            .iter()
            .map(|f| {
                row(
                    t,
                    t.dim,
                    &f.name,
                    format!("{} → {}", f.installed, f.available),
                    f.is_pinned.then(|| ("pinned".into(), t.dim)),
                )
            })
            .collect(),
        Probed::NotRead(why) => unread(t, why),
    };
    out.push(part(t, "Homebrew", brew));
    let npm = match &s.npm {
        Probed::Read(n) if n.packages.is_empty() => {
            vec![row(t, t.done, "Packages", "none behind".into(), None)]
        }
        Probed::Read(n) => n
            .packages
            .iter()
            .map(|p| {
                row(
                    t,
                    t.dim,
                    &p.name,
                    format!("{} → {}", p.installed, p.latest),
                    None,
                )
            })
            .collect(),
        Probed::NotRead(why) => unread(t, why),
    };
    out.push(part(t, "npm", npm));
    for (kind, title) in [
        (SoftwareToolKind::Harness, "Agent harnesses"),
        (SoftwareToolKind::Tool, "Tools"),
    ] {
        let rows: Vec<Div> = s
            .tools
            .iter()
            .filter(|x| x.kind == kind)
            .map(|x| match (&x.path, &x.version, &x.not_read) {
                (None, _, _) => row(t, t.dim, &x.name, "not installed".into(), None),
                (Some(_), Some(v), _) => row(t, t.done, &x.name, v.clone(), None),
                (Some(_), None, why) => row(
                    t,
                    t.dim,
                    &x.name,
                    why.clone().unwrap_or_else(|| "version not read".into()),
                    None,
                ),
            })
            .collect();
        if !rows.is_empty() {
            out.push(part(t, title, rows));
        }
    }
    let mut when = format!("Read at {}", hhmm(s.read_at));
    if s.is_reading_again {
        when.push_str(", reading again");
    }
    out.push(kit::note(t, when, Some(t.dim)));
    if let Some(e) = &state.error {
        out.push(kit::note(
            t,
            format!("Not read again, so this is as it was: {e}"),
            Some(t.error),
        ));
    }
    out
}
