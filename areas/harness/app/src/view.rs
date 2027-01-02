//! Agent setup on the kit's skeleton. The first screen says whether the
//! agents can run with their skills current: one line when they can, and
//! otherwise only what is off, each with its fix. The list reaches every
//! harness, tool and skills checkout for a closer look or a sync.

use crate::state::{self as agents, Checkout, Chosen, Fix, Off, Report, Tone, Tool};
use crate::{HarnessPage, tokens};
use ahjo_app_kit::theme::{Theme, size, theme};
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::pane;
use gpui::{AnyElement, Context, Div, Hsla, SharedString, Window, div, prelude::*, px};

impl HarnessPage {
    pub(crate) fn render_agents(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx).clone();
        let reports = self.harness_reports();
        let several = reports.len() > 1;
        // Every tool and checkout any place reports, once, by id and path.
        let mut tools: Vec<&Tool> = vec![];
        let mut checkouts: Vec<&Checkout> = vec![];
        for (_, r) in &reports {
            for tl in &r.tools {
                if tools.iter().all(|x| x.id != tl.id) {
                    tools.push(tl);
                }
            }
            for c in &r.checkouts {
                if checkouts.iter().all(|x| x.path != c.path) {
                    checkouts.push(c);
                }
            }
        }
        let off: Vec<(&str, Off)> = reports
            .iter()
            .flat_map(|(n, r)| agents::off(r).into_iter().map(move |o| (*n, o)))
            .collect();

        let list_head = pane::list_head(&t, Some(self.sub_switch(&t, cx).into_any_element()))
            .child(
                pane::act(&t, "agents-refresh", "↻")
                    .debug_selector(|| "agents-refresh".into())
                    .tooltip(kit::tip("Read the tools, checkouts and skills again"))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.harness_refresh(cx);
                        s.catalog_load(cx);
                    })),
            );
        let mut rows = div().flex().flex_col().child(
            div()
                .px(px(size::ROW_PAD))
                .pb(px(size::HEAD_GAP))
                .debug_selector(|| "skill-find".into())
                .child(self.inputs.find.clone()),
        );
        let mut errors: Vec<_> = self
            .state
            .frame_errors
            .iter()
            .enumerate()
            .map(|(i, ((node, _), error))| {
                div()
                    .debug_selector(|| "agents-frame-error".into())
                    .pb(px(size::HEAD_GAP))
                    .text_color(t.error)
                    .child(ahjo_app_kit::widgets::select::label(
                        ("frame-error", i),
                        format!("{}: {error}", self.host.node_name(node, cx)),
                    ))
            })
            .collect();
        if !reports.is_empty() {
            rows = rows.children(
                std::mem::take(&mut errors)
                    .into_iter()
                    .map(|error| error.px(px(size::ROW_PAD))),
            );
        }
        if !reports.is_empty() {
            let (meta, colour) = if off.is_empty() {
                ("ready".to_string(), None)
            } else {
                (
                    format!("{} to fix", off.len()),
                    Some(tone_colour(&t, worst_tone(off.iter().map(|(_, o)| o.tone)))),
                )
            };
            rows = rows.child(self.row(
                &t,
                "agents-overview",
                "Overview",
                None,
                Some((meta, colour)),
                Chosen::Overview,
                cx,
            ));
        }
        for (label, harness) in [("Harnesses", true), ("Tools", false)] {
            let group: Vec<&&Tool> = tools
                .iter()
                .filter(|x| x.skills.is_some() == harness)
                .collect();
            if group.is_empty() {
                continue;
            }
            rows = rows.child(pane::label(&t, label));
            for tool in group {
                let states: Vec<(String, Tone)> = reports
                    .iter()
                    .filter_map(|(_, r)| {
                        let mine = r.tools.iter().find(|x| x.id == tool.id)?;
                        Some(agents::tool_state(r, mine))
                    })
                    .collect();
                let (word, _) = worst(states.into_iter());
                let signed_out = reports.iter().any(|(_, r)| {
                    r.tools
                        .iter()
                        .any(|x| x.id == tool.id && x.path.is_some() && x.signed_in == Some(false))
                });
                let meta = if signed_out {
                    Some((
                        "not signed in".to_string(),
                        Some(tone_colour(&t, Tone::Behind)),
                    ))
                } else if word != "available" {
                    Some((word.clone(), None))
                } else {
                    None
                };
                rows = rows.child(self.row(
                    &t,
                    &format!("agents-tool-{}", tool.id),
                    &tool.name,
                    Some(format!("agents-tool-state-{}-{word}", tool.id)),
                    meta,
                    Chosen::Tool(tool.id.clone()),
                    cx,
                ));
            }
        }
        if !checkouts.is_empty() {
            rows = rows.child(pane::label(&t, "Skills from"));
            for c in &checkouts {
                let word = worst_word(reports.iter().filter_map(|(_, r)| {
                    let mine = r.checkouts.iter().find(|x| x.path == c.path)?;
                    agents::checkout_word(r, mine)
                }));
                let meta = word.map(|(w, tone)| (w, Some(tone_colour(&t, tone))));
                rows = rows.child(self.row(
                    &t,
                    &format!("agents-checkout-{}", c.path),
                    agents::called(c, checkouts.iter().copied()),
                    None,
                    meta,
                    Chosen::Checkout(c.path.clone()),
                    cx,
                ));
            }
        }
        // Below the short groups, so its rows arriving move nothing.
        rows = rows.child(self.catalog_rows(&t, cx));
        let list = pane::list(&t, "agents-list", list_head, rows);
        let list = (self.host).column(crate::shape_view::SHAPE_LIST, list, window, cx);

        let detail = if !errors.is_empty() {
            pane::detail(
                &t,
                "agents-detail",
                pane::head(&t),
                div().flex().flex_col().children(errors),
            )
        } else if reports.is_empty() {
            let nodes: Vec<String> = self.host.nodes(cx).into_iter().map(|n| n.name).collect();
            let words = if nodes.is_empty() {
                "No device answers yet.".to_string()
            } else {
                format!("Reading the agents on {}…", nodes.join(", "))
            };
            pane::detail(
                &t,
                "agents-detail",
                pane::head(&t),
                pane::empty(&t, words, None).p_0(),
            )
        } else if let Some(path) = self.catalog.chosen.clone() {
            self.catalog_detail(&t, &path, cx)
        } else {
            match self.state.chosen.clone() {
                Chosen::Tool(id) if tools.iter().any(|x| x.id == id) => {
                    self.tool_detail(&t, &reports, &id, several, cx)
                }
                Chosen::Checkout(path) => match checkouts.iter().find(|c| c.path == path) {
                    Some(c) => {
                        let name = agents::called(c, checkouts.iter().copied());
                        self.checkout_detail(&t, &reports, name, &path, several, cx)
                    }
                    None => self.overview(&t, &tools, &off, several, cx),
                },
                _ => self.overview(&t, &tools, &off, several, cx),
            }
        };
        pane::page(&t, list, detail)
            .text_color(t.text)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn row(
        &self,
        t: &Theme,
        id: &str,
        name: &str,
        // What the name tells tests, beside what it shows.
        name_selector: Option<String>,
        meta: Option<(String, Option<Hsla>)>,
        pick: Chosen,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let chosen = self.catalog.chosen.is_none() && self.state.chosen == pick;
        let selector = id.to_string();
        pane::row(t, SharedString::from(id.to_string()), chosen)
            .debug_selector(move || selector)
            .child(
                pane::cell(name.to_string())
                    .when_some(name_selector, |d, sel| d.debug_selector(move || sel)),
            )
            .children(meta.map(|(m, c)| pane::meta(t, m, c)))
            .on_click(cx.listener(move |s, _, _, cx| {
                if s.shape.editing {
                    return;
                }
                s.state.chosen = pick.clone();
                s.catalog.chosen = None;
                cx.notify();
            }))
    }

    /// The first screen: one line when all is in order; otherwise each
    /// thing that is off with its fix.
    fn overview(
        &self,
        t: &Theme,
        tools: &[&Tool],
        off: &[(&str, Off)],
        several: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let head = pane::head(t).child(pane::title(t, "Overview"));
        let body = if off.is_empty() {
            let running: Vec<String> = tools
                .iter()
                .filter(|x| x.skills.is_some() && x.path.is_some())
                .map(|x| match &x.version {
                    Some(v) => format!("{} {v}", x.name),
                    None => x.name.clone(),
                })
                .collect();
            div()
                .debug_selector(|| "agents-ready".into())
                .child(if running.is_empty() {
                    "Nothing to fix: every selected skill is linked and level with its checkout."
                        .to_string()
                } else {
                    format!(
                        "Ready: {}. Every selected skill is linked and level with its checkout.",
                        running.join(", ")
                    )
                })
        } else {
            let count = off.len();
            let mut rows = div()
                .debug_selector(move || format!("agents-off-{count}"))
                .flex()
                .flex_col();
            for (node, o) in off {
                rows = rows.child(self.off_row(t, node, o, several, cx));
            }
            rows
        };
        pane::detail(t, "agents-detail", head, body)
    }

    /// One thing that is off: its name, what is wrong, and its fix (a
    /// Sync, or the words of what to do by hand).
    fn off_row(
        &self,
        t: &Theme,
        node: &str,
        o: &Off,
        several: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let subject = if several {
            format!("{} on {}", o.subject, self.host.node_name(node, cx))
        } else {
            o.subject.clone()
        };
        let mut words = div()
            .text_color(tone_colour(t, o.tone))
            .child(o.what.clone());
        if let Some(f) = &o.failure {
            let selector = format!("agents-sync-message-{f}");
            words = words.debug_selector(move || selector);
        }
        let fix: AnyElement = match &o.fix {
            Fix::Sync { path, setup } => div()
                .flex()
                .child(self.sync_button(t, node, path, *setup, cx))
                .into_any_element(),
            Fix::Link { path } => div()
                .flex()
                .child(self.link_button(t, node, path, cx))
                .into_any_element(),
            Fix::Words(w) => div()
                .text_color(t.text2)
                .child(w.clone())
                .into_any_element(),
        };
        let row = div()
            .flex()
            .items_start()
            .gap(px(size::HEAD_GAP))
            .py(px(tokens::OFF_PAD))
            .border_b_1()
            .border_color(t.rule())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_color(t.text).child(subject))
                    .child(words),
            )
            .child(div().flex_none().max_w(px(tokens::FIX_W)).child(fix));
        match (&o.failure, &o.checkout) {
            (Some(_), Some(path)) => {
                let selector = format!("agents-sync-failure-{node}-{path}");
                row.debug_selector(move || selector)
            }
            _ => row,
        }
    }

    fn sync_button(
        &self,
        t: &Theme,
        node: &str,
        path: &str,
        setup: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let busy = self.state.asked(agents::Asked::Sync, node, path);
        let why = if setup {
            "Fetch, fast-forward to its upstream and run its setup, in a new session"
        } else {
            "Fetch and fast-forward to its upstream, in a new session"
        };
        let (n, p) = (node.to_string(), path.to_string());
        let selector = format!("agents-sync-{node}-{path}");
        let b = kit::button(
            t,
            SharedString::from(format!("sync-{node}-{path}")),
            if busy { "Syncing…" } else { "Sync" },
            Kind::Plain,
        )
        .debug_selector(move || selector)
        .tooltip(kit::tip(why));
        if busy {
            b.opacity(tokens::DIMMED)
        } else {
            b.on_click(cx.listener(move |s, _, _, cx| s.harness_sync(&n, &p, cx)))
        }
    }

    /// Mirrors the checkout's skills selected in ~/.agents/skills into other folders missing them.
    fn link_button(
        &self,
        t: &Theme,
        node: &str,
        path: &str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let busy = self.state.asked(agents::Asked::Link, node, path);
        let (n, p) = (node.to_string(), path.to_string());
        let selector = format!("agents-link-{node}-{path}");
        let b = kit::button(
            t,
            SharedString::from(format!("link-{node}-{path}")),
            if busy { "Linking…" } else { "Link" },
            Kind::Plain,
        )
        .debug_selector(move || selector)
        .tooltip(kit::tip(
            "Mirror its skills selected in ~/.agents/skills into other skills folders missing them",
        ));
        if busy {
            b.opacity(tokens::DIMMED)
        } else {
            b.on_click(cx.listener(move |s, _, _, cx| s.harness_link(&n, &p, cx)))
        }
    }

    fn tool_detail(
        &self,
        t: &Theme,
        reports: &[(&str, &Report)],
        id: &str,
        several: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let at: Vec<(&str, &Report, &Tool)> = reports
            .iter()
            .filter_map(|(n, r)| Some((*n, *r, r.tools.iter().find(|x| x.id == id)?)))
            .collect();
        let head = pane::head(t).child(pane::title(t, at[0].2.name.clone()));
        let mut body = div().flex().flex_col().gap(px(size::SECTION_GAP));
        for (node, r, tl) in &at {
            let mut lines = div().flex().flex_col();
            lines = lines.child(pane::line(
                t,
                "Command",
                match &tl.path {
                    Some(p) => div().child(ahjo_app_kit::widgets::select::words(p.clone())),
                    None => div()
                        .text_color(t.dim)
                        .child(format!("{} is not installed", tl.command)),
                },
            ));
            if tl.path.is_some() {
                lines = lines.child(pane::line(
                    t,
                    "Version",
                    div().child(ahjo_app_kit::widgets::select::words(
                        tl.version.clone().unwrap_or_else(|| "unknown".into()),
                    )),
                ));
                // Said only when the harness tells: most do not.
                if let Some(signed_in) = tl.signed_in {
                    lines = lines.child(pane::line(
                        t,
                        "Signed in",
                        if signed_in {
                            div().child("yes")
                        } else {
                            div()
                                .text_color(tone_colour(t, Tone::Behind))
                                .child(format!("no: run {} and sign in", tl.command))
                        },
                    ));
                }
                lines = lines.child(pane::line(
                    t,
                    "Credentials",
                    div().child(if tl.credentials_present {
                        "on this device"
                    } else {
                        "not found"
                    }),
                ));
            }
            if let Some(folder) = &tl.skills {
                let linked = agents::tool_skills(r, tl)
                    .iter()
                    .filter(|s| s.links.get(folder).is_some_and(|l| l != "missing"))
                    .count();
                let path = r
                    .folders
                    .iter()
                    .find(|f| &f.id == folder)
                    .map_or(folder.clone(), |f| f.path.clone());
                lines = lines.child(pane::line(
                    t,
                    "Skills",
                    div().child(ahjo_app_kit::widgets::select::words(format!(
                        "{} in {path}",
                        agents::skills(linked)
                    ))),
                ));
            }
            if !tl.settings.is_empty() {
                let mut files = div().flex().flex_col();
                for st in &tl.settings {
                    files = files.child(div().when(!st.present, |d| d.text_color(t.dim)).child(
                        if st.present {
                            st.path.clone()
                        } else {
                            format!("{} (none)", st.path)
                        },
                    ));
                }
                lines = lines.child(pane::line(t, "Settings", files));
            }
            // What is off with the harness itself. What is off in a checkout
            // is said once, on the overview and on that checkout.
            let mine: Vec<Off> = agents::off(r)
                .into_iter()
                .filter(|o| o.checkout.is_none() && o.subject == tl.name)
                .collect();
            let mut part = if several {
                pane::section(t, self.host.node_name(node, cx))
            } else {
                div().flex().flex_col()
            };
            part = part.child(lines);
            if !mine.is_empty() {
                let mut rows = div().flex().flex_col();
                for o in &mine {
                    rows = rows.child(self.off_row(t, node, o, false, cx));
                }
                part = part.child(
                    pane::section(t, "To fix")
                        .pt(px(size::SECTION_GAP))
                        .child(rows),
                );
            }
            body = body.child(part);
        }
        pane::detail(t, "agents-detail", head, body)
    }

    fn checkout_detail(
        &self,
        t: &Theme,
        reports: &[(&str, &Report)],
        name: &str,
        path: &str,
        several: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let at: Vec<(&str, &Report, &Checkout)> = reports
            .iter()
            .filter_map(|(n, r)| Some((*n, *r, r.checkouts.iter().find(|c| c.path == path)?)))
            .collect();
        let mut head = pane::head(t).child(pane::title(t, name.to_string()));
        for (node, r, c) in &at {
            let unlinked = agents::off(r)
                .iter()
                .any(|o| o.checkout.as_deref() == Some(path) && matches!(o.fix, Fix::Link { .. }));
            if unlinked {
                head = head.child(self.link_button(t, node, path, cx));
            }
            head = head.child(self.sync_button(t, node, path, c.setup.is_some(), cx));
        }
        let mut body = div().flex().flex_col().gap(px(size::SECTION_GAP));
        for (node, r, c) in &at {
            let mut lines = div()
                .flex()
                .flex_col()
                .child(pane::line(
                    t,
                    "Path",
                    div().child(ahjo_app_kit::widgets::select::words(path.to_owned())),
                ))
                .child(pane::line(
                    t,
                    "At",
                    div()
                        .debug_selector({
                            let commit = c.commit.clone().unwrap_or_default();
                            move || format!("agents-commit-{commit}")
                        })
                        .flex()
                        .gap(px(size::HEAD_GAP))
                        .child(ahjo_app_kit::widgets::select::words(format!(
                            "{} {}",
                            c.branch.as_deref().unwrap_or("detached"),
                            c.commit.as_deref().unwrap_or("")
                        )))
                        .children(c.subject.clone().map(|s| pane::cell(s).text_color(t.text2))),
                ))
                .child(pane::line(
                    t,
                    "Upstream",
                    div().child(ahjo_app_kit::widgets::select::words(
                        agents::upstream_words(c),
                    )),
                ));
            if c.dirty {
                lines = lines.child(pane::line(t, "Local changes", div().child("yes")));
            }
            if let Some(s) = &c.setup {
                lines = lines.child(pane::line(
                    t,
                    "Setup",
                    div().child(ahjo_app_kit::widgets::select::words(format!("./{s}"))),
                ));
            }
            lines = lines.child(pane::line(
                t,
                "Skills",
                div().child(agents::skills(agents::checkout_skills(r, c).len())),
            ));
            let mine: Vec<Off> = agents::off(r)
                .into_iter()
                .filter(|o| o.checkout.as_deref() == Some(path))
                .collect();
            // What is off, first; its Link and Sync are in the head.
            for o in &mine {
                let mut fix = div()
                    .text_color(tone_colour(t, o.tone))
                    .child(o.what.clone());
                if let Some(f) = &o.failure {
                    let selector = format!("agents-sync-message-{f}");
                    fix = fix.debug_selector(move || selector);
                }
                let mut value = div().flex().flex_col().child(fix);
                if let Fix::Words(w) = &o.fix {
                    value = value.child(div().text_color(t.text2).child(w.clone()));
                }
                let mut line = pane::line(t, "To fix", value);
                if o.failure.is_some() {
                    let selector = format!("agents-sync-failure-{node}-{path}");
                    line = line.debug_selector(move || selector);
                }
                lines = div().flex().flex_col().child(line).child(lines);
            }
            body = body.child(if several {
                pane::section(t, self.host.node_name(node, cx)).child(lines)
            } else {
                lines
            });
        }
        pane::detail(t, "agents-detail", head, body)
    }
}

/// Needs the user in the theme's colour for it, broken in its error
/// colour, the rest quiet.
fn tone_colour(t: &Theme, tone: Tone) -> Hsla {
    match tone {
        Tone::Behind | Tone::Unlinked => t.needs,
        Tone::Error => t.error,
        Tone::Plain => t.dim,
        Tone::Ok => t.text2,
    }
}

fn rank(t: Tone) -> u8 {
    match t {
        Tone::Error => 0,
        Tone::Behind | Tone::Unlinked => 1,
        Tone::Plain => 2,
        Tone::Ok => 3,
    }
}

fn worst_tone(tones: impl Iterator<Item = Tone>) -> Tone {
    tones.min_by_key(|t| rank(*t)).unwrap_or(Tone::Ok)
}

/// The word of the place that most needs the user.
fn worst(states: impl Iterator<Item = (String, Tone)>) -> (String, Tone) {
    states
        .min_by_key(|(_, t)| rank(*t))
        .unwrap_or(("—".into(), Tone::Plain))
}

fn worst_word(states: impl Iterator<Item = (String, Tone)>) -> Option<(String, Tone)> {
    states.min_by_key(|(_, t)| rank(*t))
}
