//! The Skills view: every skill an agent can be given, with what it is
//! for, where it comes from and which harnesses see it; found by its
//! words, opened to read and changed in place. What is out of step with
//! its checkout, and its Sync or Link, is on the same list.

use crate::HarnessPage;
use crate::shape_state::{self as sh, Load, Pick, Shape};
use ahjo_app_kit::text::fuzzy;
use ahjo_app_kit::theme::{Theme, size};
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::{markdown, pane};
use gpui::{Context, Div, SharedString, div, prelude::*, px};

/// What the catalog read: each harness's view of one folder.
#[derive(Default)]
pub(crate) struct Catalog {
    /// The read it shows, or waits for: what an earlier one answers, of
    /// another folder or device, is not for it.
    pub read: u64,
    pub shapes: Vec<Shape>,
    pub error: Option<String>,
    /// The skill opened, by its file.
    pub chosen: Option<String>,
}

/// One skill, as every harness sees it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    pub name: String,
    pub description: String,
    pub path: String,
    pub origin: sh::Origin,
    /// The harnesses that see it, by name.
    pub seen: Vec<&'static str>,
    /// When a harness loads it that does not at the start.
    pub later: Vec<String>,
    /// Why a harness that finds it does not use it.
    pub why: Vec<String>,
    /// Whether a harness whose files Ahjo changes finds it.
    pub edits: bool,
}

/// The skills of every harness's view, once each: two paths to the same
/// file (a link) are one skill.
pub(crate) fn entries(shapes: &[Shape]) -> Vec<Entry> {
    let mut out: Vec<(String, Entry)> = vec![];
    for shape in shapes {
        let harness = sh::harness(&shape.harness).map_or("?", |h| h.name);
        for s in &shape.skills {
            let key = s.target.clone().unwrap_or_else(|| s.path.clone());
            let at = match out.iter().position(|(k, _)| *k == key) {
                Some(at) => at,
                None => {
                    out.push((
                        key,
                        Entry {
                            name: s.name.clone(),
                            description: s.description.clone(),
                            path: s.path.clone(),
                            origin: s.origin,
                            seen: vec![],
                            later: vec![],
                            why: vec![],
                            edits: false,
                        },
                    ));
                    out.len() - 1
                }
            };
            let e = &mut out[at].1;
            e.edits |= sh::edits(&shape.harness);
            if s.load == Load::Off {
                if let Some(w) = &s.why {
                    e.why.push(format!("{harness}: {w}"));
                }
                continue;
            }
            if s.load == Load::Later
                && let Some(w) = &s.why
            {
                e.later.push(format!("{harness}: {w}"));
            }
            if !e.seen.contains(&harness) {
                e.seen.push(harness);
            }
        }
    }
    let mut out: Vec<Entry> = out.into_iter().map(|(_, e)| e).collect();
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

/// The skills `find` answers, best first: every word in a skill's name or
/// description, a slipped letter forgiven.
pub(crate) fn matching<'a>(all: &'a [Entry], find: &str) -> Vec<&'a Entry> {
    fuzzy::filter(find, all, |e| vec![e.name.clone(), e.description.clone()])
        .into_iter()
        .map(|found| &all[found.index])
        .collect()
}

impl HarnessPage {
    /// Reads every harness's skills for the Agent view's folder, or the
    /// home folder before one is picked.
    pub(crate) fn catalog_load(&mut self, cx: &mut Context<Self>) {
        let read = self.shape.next_read();
        self.catalog.read = read;
        self.catalog.shapes.clear();
        self.catalog.error = None;
        let dir = if self.shape.dir.is_empty() {
            "~".to_owned()
        } else {
            self.shape.dir.clone()
        };
        if self.shape.node.is_empty() {
            match self.host.first(cx) {
                Some(n) => self.shape.node = n.to_string(),
                None => return,
            }
        }
        let node = self.shape.node.clone();
        for harness in sh::HARNESSES.iter().filter(|h| h.reads) {
            let input = ahjo_harness_contract::commands::ShowShape {
                dir: dir.clone(),
                harness: Some(harness.id.into()),
            };
            self.harness_call(&node, input, cx, move |page, answer, cx| {
                let c = &mut page.catalog;
                if c.read != read {
                    return;
                }
                match answer {
                    Ok(answer) => {
                        let shape = answer.result;
                        c.shapes.retain(|s| s.harness != shape.harness);
                        c.shapes.push(shape);
                        c.shapes.sort_by(|a, b| a.harness.cmp(&b.harness));
                        c.error = None;
                    }
                    // The page says it already, for the whole node.
                    Err(e) if e.code == "area_closed" => c.error = None,
                    Err(e) => c.error = Some(e.message),
                }
                cx.notify();
            });
        }
    }

    pub(crate) fn catalog_open(&mut self, path: String, cx: &mut Context<Self>) {
        if self.shape.editing {
            self.host.report(
                ahjo_app_kit::frame::Status::failure(
                    "Save or discard the open file first (Ctrl+S, Escape)",
                ),
                cx,
            );
            return;
        }
        self.catalog.chosen = Some(path.clone());
        self.shape.pick = Pick::File(path.clone());
        self.file_read(path, cx);
        cx.notify();
    }

    /// The catalog's rows in the Skills list, under the finder.
    pub(crate) fn catalog_rows(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let find = self.inputs.find.read(cx).text.clone();
        let all = entries(&self.catalog.shapes);
        let shown = matching(&all, &find);
        let mut rows = div().flex().flex_col();
        rows = rows.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .pr(px(size::ROW_PAD))
                .child(pane::label(t, "Skills"))
                .child(kit::count(t, shown.len())),
        );
        if let Some(e) = &self.catalog.error {
            rows = rows.child(
                div()
                    .debug_selector(|| "skills-error".into())
                    .px(px(size::ROW_PAD))
                    .child(kit::note(t, e.clone(), Some(t.error))),
            );
        }
        for e in shown {
            // Two skills may have one name.
            let selector = format!("skill-{}", e.path);
            let path = e.path.clone();
            let chosen = self.catalog.chosen.as_deref() == Some(&e.path);
            let marks = if e.seen.is_empty() {
                "unseen".to_string()
            } else {
                e.seen
                    .iter()
                    .map(|h| h.split_whitespace().next().unwrap_or(h))
                    .collect::<Vec<_>>()
                    .join(" · ")
            };
            rows = rows.child(
                pane::row(t, SharedString::from(selector.clone()), chosen)
                    .debug_selector(move || selector)
                    .tooltip(kit::tip(e.description.clone()))
                    .child(pane::cell(e.name.clone()))
                    .child(pane::meta(t, marks, e.seen.is_empty().then_some(t.needs)))
                    .on_click(cx.listener(move |s, _, _, cx| s.catalog_open(path.clone(), cx))),
            );
        }
        rows
    }

    /// One skill: what it is for, who sees it and from where, then its
    /// SKILL.md, read or edited in place.
    pub(crate) fn catalog_detail(&mut self, t: &Theme, path: &str, cx: &mut Context<Self>) -> Div {
        let all = entries(&self.catalog.shapes);
        let Some(e) = all.iter().find(|e| e.path == path).cloned() else {
            return pane::detail(
                t,
                "skill-detail",
                pane::head(t),
                pane::empty(t, "That skill is gone.", None),
            );
        };
        let home = self
            .catalog
            .shapes
            .first()
            .map(|s| s.home_dir.clone())
            .unwrap_or_default();
        let v = &self.shape;
        let mut head = pane::head(t)
            .px(px(size::PAD))
            .child(pane::title(t, e.name.clone()));
        if v.editing {
            head = head
                .child(
                    kit::button(
                        t,
                        "skill-save",
                        if v.saving { "Saving…" } else { "Save" },
                        Kind::Primary,
                    )
                    .debug_selector(|| "skill-save".into())
                    .on_click(cx.listener(|s, _, _, cx| s.file_save(cx))),
                )
                .child(
                    pane::act(t, "skill-discard", "Discard")
                        .on_click(cx.listener(|s, _, window, cx| s.file_discard(window, cx))),
                );
        } else if e.edits {
            head = head.child(
                pane::act(t, "skill-edit", "Edit")
                    .debug_selector(|| "skill-edit".into())
                    .tooltip(kit::tip("Change its SKILL.md here; Ctrl+S saves"))
                    .on_click(cx.listener(|s, _, window, cx| s.file_edit(window, cx))),
            );
        }
        let mut facts = div()
            .px(px(size::PAD))
            .pt(px(size::PAD))
            .flex()
            .flex_col()
            .gap(px(size::HEAD_GAP))
            .child(
                div()
                    .font_family(t.ty.reading)
                    .text_size(px(t.ty.read))
                    .whitespace_normal()
                    .child(e.description.clone()),
            );
        let mut lines = div().flex().flex_col();
        let seen = if e.seen.is_empty() {
            "no harness".to_string()
        } else {
            e.seen.join(", ")
        };
        lines = lines.child(pane::line(t, "Seen by", div().child(seen)));
        lines = lines.child(pane::line(t, "From", div().child(e.origin.word())));
        lines = lines.child(pane::line(
            t,
            "File",
            div().child(ahjo_app_kit::widgets::select::words(sh::short(
                &e.path, None, &home,
            ))),
        ));
        for w in &e.later {
            let when = ahjo_app_kit::widgets::select::words(sh::at_home(w, &home));
            lines = lines.child(pane::line(t, "Loads", div().child(when)));
        }
        for w in &e.why {
            lines = lines.child(pane::line(
                t,
                "Not used",
                div()
                    .text_color(t.needs)
                    .child(ahjo_app_kit::widgets::select::words(sh::at_home(w, &home))),
            ));
        }
        facts = facts.child(lines);
        let mut body = div().size_full().flex().flex_col().child(facts);
        let opened = v.file.as_ref().filter(|f| f.path == e.path);
        match opened {
            None => body = body.child(pane::empty(t, "Reading…", None)),
            Some(_) if v.editing => {
                body = body.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .mt(px(size::HEAD_GAP))
                        .border_t_1()
                        .border_color(t.divider)
                        .child(self.inputs.reader.clone()),
                )
            }
            Some(f) => {
                let look = markdown::Look {
                    t,
                    refs: false,
                    on_link: None,
                    select: None,
                };
                let blocks = markdown::parse(sh::without_front_matter(&f.text));
                body = body.child(
                    pane::scroll("skill-read")
                        .flex_1()
                        .p(px(size::PAD))
                        .font_family(t.ty.reading)
                        .text_size(px(t.ty.read))
                        .child(
                            markdown::render(&look, "skill-prose", &blocks)
                                .max_w(px(size::READING)),
                        ),
                );
            }
        }
        pane::detail_frame(head, body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sh::SeenSkill;

    fn shape(harness: &str, skills: Vec<SeenSkill>) -> Shape {
        Shape {
            harness: harness.into(),
            skills,
            ..Shape::default()
        }
    }

    #[test]
    fn a_skill_two_harnesses_reach_through_links_is_one_skill() {
        let skill = |path: &str, load| SeenSkill {
            name: "handoff".into(),
            description: "Leave a handoff".into(),
            path: path.into(),
            target: Some("/home/u/skills/handoff/SKILL.md".into()),
            load,
            ..SeenSkill::default()
        };
        let all = entries(&[
            shape(
                "claude",
                vec![skill(
                    "/home/u/.claude/skills/handoff/SKILL.md",
                    Load::Start,
                )],
            ),
            shape(
                "codex",
                vec![skill(
                    "/home/u/.agents/skills/handoff/SKILL.md",
                    Load::Start,
                )],
            ),
        ]);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].seen, ["Claude Code", "Codex"]);
        assert_eq!(matching(&all, "hand LEAVE").len(), 1);
        assert_eq!(matching(&all, "hnadoff").len(), 1, "a slip forgiven");
        assert!(matching(&all, "deploy").is_empty());
    }

    #[test]
    fn a_skill_asked_for_by_name_is_seen_and_says_when_it_loads() {
        let skill = |load, why: Option<&str>| SeenSkill {
            path: "/home/u/a/SKILL.md".into(),
            load,
            why: why.map(str::to_owned),
            ..SeenSkill::default()
        };
        let asked = skill(Load::Later, Some("only when asked for by name"));
        let all = entries(&[
            shape("claude", vec![asked]),
            shape("codex", vec![skill(Load::Start, None)]),
        ]);
        assert_eq!(all[0].seen, ["Claude Code", "Codex"]);
        assert_eq!(all[0].later, ["Claude Code: only when asked for by name"]);
        assert!(all[0].why.is_empty());
    }

    #[test]
    fn a_skill_is_edited_only_where_a_harness_ahjo_edits_finds_it() {
        let skill = |path: &str| SeenSkill {
            name: "handoff".into(),
            path: path.into(),
            ..SeenSkill::default()
        };
        let all = entries(&[
            shape("claude", vec![skill("/home/u/a/SKILL.md")]),
            shape(
                "grok",
                vec![skill("/home/u/a/SKILL.md"), skill("/home/u/b/SKILL.md")],
            ),
        ]);
        let edits: Vec<_> = all.iter().map(|e| (e.path.as_str(), e.edits)).collect();
        assert_eq!(
            edits,
            [("/home/u/a/SKILL.md", true), ("/home/u/b/SKILL.md", false)]
        );
    }
}
