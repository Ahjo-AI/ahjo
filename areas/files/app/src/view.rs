//! Drawing the page: the list (recent changes, the tree, or what a find
//! found) beside the opened file, in the shared page skeleton.
mod diffs;
mod reader;
mod tabs;
mod theirs;
mod zoomed;

use crate::open::ON_DISK;
use crate::open::{OnDisk, Question, Show};
use crate::page::{FilesPage, Naming, Pick, Rename, RenameIn};
use crate::store::{self, Side};
use crate::store::{format, paths, tabs::Key, tree::Row};
use ahjo_app_kit::drag::NodeFile;
use ahjo_app_kit::popup::{OpensPopup, Spot};
use ahjo_app_kit::theme::{Theme, fade, size, theme};
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::merge;
use ahjo_app_kit::widgets::pane;
use ahjo_core::NodeId;
use ahjo_files_contract::{Changed, Match};
use gpui::{
    AnyElement, Context, Div, MouseButton, Render, SharedString, Window, div, prelude::*, px,
};

/// Under each of these widths a file's header leaves out one more of its
/// least needed words. The Files panel is often about 420 wide,
/// where the name needs the room the zoom steps would take.
const HEAD_NARROW: [f32; 3] = [640., 520., 440.];
/// JetBrains Mono's advance, as a share of its size: how many letters of a
/// name fit a width.
const ADVANCE: f32 = 0.6;
/// Recent changes shown before More.
const RECENT_FIRST: usize = 6;
/// A tree level's indent.
const INDENT: f32 = 12.;
/// The disclosure's column.
const DISCLOSURE: f32 = 12.;
/// Letters kept for a row's age.
const AGE: usize = 4;

/// Room left above a change or heading scrolled to, in pixels and lines.
pub const GO_ROOM: f32 = 24.;
pub const GO_LINES: usize = 3;

/// Whether the open file shows as rendered Markdown.
pub fn rendered(p: &FilesPage) -> bool {
    p.reading()
}

/// A width as last laid out.
pub type Width = std::rc::Rc<std::cell::Cell<Option<f32>>>;

/// Records the width of what it is put in, and draws again when it
/// changed.
fn measure(width: Width) -> impl IntoElement {
    gpui::canvas(
        move |bounds, window, cx| {
            let now = Some(f32::from(bounds.size.width));
            if width.get() != now {
                width.set(now);
                // A refresh asked for while drawing is dropped, so ask after it.
                window.defer(cx, |window, _| window.refresh());
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

/// How many letters fit `width` pixels of text.
fn letters(width: f32) -> usize {
    (width / (size::TEXT * ADVANCE)).floor().max(4.) as usize
}

/// One line of the list.
#[derive(Clone, Debug)]
pub enum Line {
    Label(String),
    /// What changed; `true` for a file under the folder line opened above it.
    Recent(Changed, bool),
    More(usize),
    /// A word in place of rows: still reading, nothing, or why not.
    Note {
        text: String,
        depth: usize,
        error: bool,
    },
    Node(Row),
    Hit(usize, Match),
    InText(String),
    /// Review: a folder where things changed (as a group of the lines
    /// after it), its newest change.
    Group(String, u64),
    /// The find going to a line of the open file: the line, and what the
    /// row says.
    Go(usize, String),
    /// A symbol of the open file the find found.
    Symbol(crate::store::symbols::Symbol),
    /// A file lines were found in, and how many.
    HitFile(String, usize),
}

impl Line {
    /// The pick this line is, when it can be picked.
    pub fn pick(&self) -> Option<Pick> {
        match self {
            Line::Recent(c, _) => Some(Pick::Recent(c.path.clone())),
            Line::More(_) => Some(Pick::More),
            Line::Node(r) => Some(Pick::Node(r.path.clone())),
            Line::Hit(i, _) => Some(Pick::Hit(*i)),
            Line::InText(_) => Some(Pick::InText),
            Line::Group(folder, _) => Some(Pick::Group(folder.clone())),
            Line::Go(line, _) => Some(Pick::Go(*line)),
            Line::Symbol(s) => Some(Pick::Symbol(s.line)),
            Line::HitFile(path, _) => Some(Pick::HitFile(path.clone())),
            Line::Label(_) | Line::Note { .. } => None,
        }
    }
}

/// The lines the list shows now.
pub fn lines(p: &FilesPage) -> Vec<Line> {
    let mut out = Vec::new();
    if p.jump.is_some() {
        return p.jump_lines();
    }
    if let Some(find) = &p.find {
        // Names first, then the lines inside files, each under its label.
        let quoted = format!("\u{201c}{}\u{201d}", find.query.trim());
        out.push(Line::Label("Names".into()));
        let names = found_lines(
            &find.found,
            0,
            format!("No file name has {quoted}"),
            &mut out,
        );
        // What is beside you stands; the rest is still being looked for.
        if find.widening && find.found.is_some() {
            out.push(Line::Note {
                text: "Looking further\u{2026}".into(),
                depth: 0,
                error: false,
            });
        }
        let scope = find
            .inside
            .as_ref()
            .map(|i| i.folder.clone())
            .or_else(|| p.text_scope());
        if let Some(folder) = scope {
            // Said, so it is plain what was searched and what was not.
            let what = if p.repository_of(&folder).as_deref() == Some(folder.as_str()) {
                "repository"
            } else {
                "folder"
            };
            out.push(Line::Label(format!(
                "Inside {what} {}",
                paths::shown(&p.tree.roots, &folder)
            )));
            match &find.inside {
                Some(inside) => {
                    let first = out.len();
                    found_lines(
                        &inside.found,
                        names,
                        format!("No file here has {quoted}"),
                        &mut out,
                    );
                    group_by_file(&mut out, first);
                }
                None => out.push(Line::InText(quoted)),
            }
        }
        return out;
    }
    let main = !p.is_panel;
    if main && p.side == Side::Changes {
        return reader::review_lines(p);
    }
    // The Reader's find shows what changed; folders are reached by the
    // path over the file.
    let tree = !(main && p.side == Side::Hidden);
    if let Some(Ok(recent)) = &p.recent
        && !recent.is_empty()
    {
        out.push(Line::Label("Changed lately".into()));
        let shown = if p.recent_more || !tree {
            recent.len()
        } else {
            RECENT_FIRST.min(recent.len())
        };
        for changed in &recent[..shown] {
            out.push(Line::Recent(changed.clone(), false));
            let Some((_, inside)) = p
                .recent_inside
                .as_ref()
                .filter(|(folder, _)| changed.files.is_some() && *folder == changed.path)
            else {
                continue;
            };
            let note = |text: String, error: bool| Line::Note {
                text,
                depth: 0,
                error,
            };
            match inside {
                None => out.push(note("Reading\u{2026}".into(), false)),
                Some(Err(why)) => out.push(note(why.clone(), true)),
                Some(Ok(files)) => {
                    out.extend(files.iter().cloned().map(|c| Line::Recent(c, true)));
                }
            }
        }
        if shown < recent.len() {
            out.push(Line::More(recent.len() - shown));
        }
        if tree {
            out.push(Line::Label("Folders".into()));
        }
    }
    if !tree {
        return out;
    }
    out.extend(tree_lines(p, p.tree.rows()));
    out
}

/// The tree's `rows`, each folder that could not be read or holds nothing
/// saying so under it; while there are no roots yet, why.
fn tree_lines(p: &FilesPage, rows: Vec<Row>) -> Vec<Line> {
    let mut out = Vec::new();
    let none = rows.is_empty();
    for row in rows {
        let failed = p.tree.failed.get(&row.path).cloned();
        let empty = row.open
            && p.tree
                .listings
                .get(&row.path)
                .is_some_and(|l| crate::store::listing::shown(l).is_empty());
        let depth = row.depth + 1;
        out.push(Line::Node(row));
        if let Some(why) = failed {
            out.push(Line::Note {
                text: why,
                depth,
                error: true,
            });
        } else if empty {
            out.push(Line::Note {
                text: "Empty".into(),
                depth,
                error: false,
            });
        }
    }
    if none {
        out.push(Line::Note {
            text: if p.no_node {
                "Not connected to the node.".into()
            } else if let Some(why) = &p.tree.away {
                why.clone()
            } else {
                "Reading…".into()
            },
            depth: 0,
            error: p.tree.away.is_some() || p.no_node,
        });
    }
    out
}

/// The lines of the side panel's Files section: the tree from the focused
/// session's folder, or from the roots.
/// The lines found inside files from `first` on, under a line for each
/// file they are in, with how many.
fn group_by_file(out: &mut Vec<Line>, first: usize) {
    let hits = out.split_off(first);
    let mut i = 0;
    while i < hits.len() {
        let Line::Hit(_, hit) = &hits[i] else {
            out.push(hits[i].clone());
            i += 1;
            continue;
        };
        let path = hit.path.clone();
        let n = hits[i..]
            .iter()
            .take_while(|l| matches!(l, Line::Hit(_, h) if h.path == path))
            .count();
        out.push(Line::HitFile(path, n));
        out.extend(hits[i..i + n].iter().cloned());
        i += n;
    }
}

/// One group of hits, numbered from `first`: still looking, why not, none,
/// or the hits (with a word first when there were more). Answers how many.
fn found_lines(
    found: &Option<Result<ahjo_files_contract::Matches, String>>,
    first: usize,
    none: String,
    out: &mut Vec<Line>,
) -> usize {
    let note = |text: String, error: bool| Line::Note {
        text,
        depth: 0,
        error,
    };
    match found {
        None => {
            out.push(note("Looking\u{2026}".into(), false));
            0
        }
        Some(Err(e)) => {
            out.push(note(e.clone(), true));
            0
        }
        Some(Ok(m)) if m.matches.is_empty() => {
            out.push(note(none, false));
            0
        }
        Some(Ok(m)) => {
            // Said first: under a long list it would never be seen.
            if m.truncated {
                out.push(note(
                    format!("Only the first {}; type more of it", m.matches.len()),
                    false,
                ));
            }
            for (i, hit) in m.matches.iter().enumerate() {
                out.push(Line::Hit(first + i, hit.clone()));
            }
            m.matches.len()
        }
    }
}

/// Letters kept before what was found when a found line is cut short to
/// show it.
const LEAD: usize = 12;

/// A found line from a little before its first find: a long line's find
/// stays in view.
fn lead_to_found<'a>(text: &'a str, query: &str) -> std::borrow::Cow<'a, str> {
    let Some(at) = crate::store::find::in_text(text, query)
        .first()
        .map(|r| r.start)
    else {
        return text.into();
    };
    let before = text[..at].chars().count();
    if before <= LEAD {
        return text.into();
    }
    let from = text[..at]
        .char_indices()
        .nth(before - LEAD)
        .map_or(0, |(i, _)| i);
    format!("\u{2026}{}", &text[from..]).into()
}

/// The colour a file's state against HEAD shows in, by the theme's
/// meanings: new is done work, taken out an error's colour, changed and not
/// committed waits on the user.
pub fn state_colour(t: &Theme, state: char) -> gpui::Hsla {
    match state {
        '?' | 'A' => t.done,
        'D' | 'C' => t.error,
        _ => t.needs,
    }
}

/// The letter a file's state shows as: U for a file git does not know yet.
pub fn state_word(state: char) -> &'static str {
    match state {
        '?' => "U",
        'A' => "A",
        'D' => "D",
        'R' => "R",
        'C' => "!",
        _ => "M",
    }
}

/// A state, said whole.
pub fn state_tip(state: char) -> &'static str {
    match state {
        '?' => "New, not yet known to git",
        'A' => "New, not committed",
        'D' => "Deleted, not committed",
        'R' => "Renamed, not committed",
        'C' => "Merge conflict: both sides changed it",
        _ => "Changed, not committed",
    }
}

impl FilesPage {
    fn rename_detail(&self, path: &str) -> Option<(&'static str, String)> {
        if self.states.get(path) != Some(&'R') {
            return None;
        }
        let (prefix, other) = match self.renames.get(path)? {
            Rename::From(source) => ("Renamed from ", source),
            Rename::To(destination) => ("Renamed to ", destination),
        };
        let repo = self.repository_of(path);
        let other = repo
            .as_deref()
            .map_or(other.as_str(), |repo| paths::relative(repo, other));
        Some((prefix, other.to_owned()))
    }

    /// Letters a row's words have in the list.
    fn row_letters(&self, indent: f32) -> usize {
        let width = self.list_room.get().unwrap_or(size::LIST) - 2. * size::ROW_PAD - indent;
        letters(width)
    }

    fn line(&self, line: Line, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let picked = line.pick().is_some_and(|l| self.pick.as_ref() == Some(&l));
        match line {
            Line::Label(text) => {
                let fit = (self.row_letters(0.) as f32 * size::TEXT / size::SMALL) as usize;
                pane::label(t, pane::middle(&text, fit))
                    .h(px(size::ROW))
                    .whitespace_nowrap()
                    .into_any_element()
            }
            Line::Note { text, depth, error } => div()
                .debug_selector({
                    let id = format!("files-note-{text}");
                    move || id
                })
                .h(px(size::ROW))
                .flex()
                .items_center()
                .pl(px(size::ROW_PAD + depth as f32 * INDENT + DISCLOSURE))
                .pr(px(size::ROW_PAD))
                .text_size(px(size::SMALL))
                .text_color(if error { t.error } else { t.dim })
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(text)
                .into_any_element(),
            Line::More(n) => pane::row(t, "recent-more", picked)
                .h(px(size::ROW))
                .debug_selector(|| "recent-more".into())
                .child(pane::meta(t, format!("{n} more"), None))
                .on_click(cx.listener(|p, _, w, cx| {
                    p.set_pick(Pick::More, cx);
                    p.activate(w, cx);
                }))
                .into_any_element(),
            Line::Recent(c, inside) => {
                let mut name = paths::base_name(&c.path).to_owned();
                let mut folder = paths::base_name(&paths::parent(&c.path)).to_owned();
                // A folder in which many files changed together.
                if let Some(n) = c.files {
                    name.push('/');
                    folder = format!("{n} files, in {folder}");
                }
                let indent = if inside { INDENT + DISCLOSURE } else { 0. };
                // An uncommitted file says how it stands, and where in its
                // repository it is.
                let state = self.states.get(&c.path).copied();
                let rename = self.rename_detail(&c.path);
                if c.modified == 0
                    && let Some(repo) = self.repository_of(&c.path)
                {
                    folder = paths::parent(&c.path)
                        .get(repo.len() + 1..)
                        .unwrap_or_default()
                        .to_owned();
                }
                let taken = if c.modified == 0 { 0 } else { AGE + 1 } + state.map_or(0, |_| 2);
                let room = self.row_letters(indent).saturating_sub(taken);
                // A folder line that cannot say where it is says how many.
                if let Some(n) = c.files {
                    let left = room.saturating_sub(name.chars().count() + 1);
                    if folder.chars().count() > (left as f32 * size::TEXT / size::SMALL) as usize {
                        folder = format!("{n} files");
                    }
                }
                let detail = rename
                    .as_ref()
                    .filter(|_| c.modified == 0)
                    .map(|(prefix, other)| (*prefix, other.as_str()))
                    .or((!folder.is_empty()).then_some(("", folder.as_str())));
                let tip = match &rename {
                    Some((prefix, other)) => format!("{}\n{prefix}{other}", c.path),
                    None => state.map_or_else(
                        || c.path.clone(),
                        |s| format!("{}\n{}", c.path, state_tip(s)),
                    ),
                };
                let path = c.path.clone();
                let is_folder = c.files.is_some();
                let selector = format!("recent-{name}");
                self.file_row(
                    t,
                    SharedString::from(format!("recent-{}", c.path)),
                    Pick::Recent(c.path.clone()),
                    picked,
                    &name,
                    detail,
                    room,
                    (c.modified != 0).then(|| format::ago(c.modified)),
                    cx,
                )
                .when_some(state.filter(|_| !picked), |row, s| {
                    row.text_color(state_colour(t, s))
                })
                .children(state.map(|s| {
                    let selector = format!("recent-state-{name}-{s}");
                    pane::meta(t, state_word(s), Some(state_colour(t, s)))
                        .debug_selector(move || selector.clone())
                }))
                .pl(px(size::ROW_PAD - size::ROW_INSET + indent))
                .debug_selector(move || selector.clone())
                .tooltip(kit::tip(tip))
                .on_popup(
                    MouseButton::Right,
                    self.menu_at(
                        Pick::Recent(c.path.clone()),
                        self.here(&c.path),
                        c.files.is_some(),
                        cx,
                    ),
                )
                .on_click(self.on_row(
                    move |p, e: &gpui::ClickEvent, w, cx| {
                        p.set_pick(Pick::Recent(path.clone()), cx);
                        // A click opens or closes a folder; a double click's
                        // second would shut what its first opened, as on the
                        // tree's folders.
                        if is_folder && e.click_count() > 1 {
                            return;
                        }
                        p.activate_as(e.click_count() > 1, w, cx);
                    },
                    cx,
                ))
                .into_any_element()
            }
            Line::Hit(i, hit) => {
                let folder = paths::parent(&hit.path);
                let place = paths::root_of(&self.tree.roots, &folder)
                    .map(|r| {
                        let inner = paths::relative(&r.path, &folder);
                        if inner == folder {
                            r.name.clone()
                        } else {
                            paths::join(&r.name, inner)
                        }
                    })
                    .unwrap_or(folder);
                let name = match hit.line {
                    Some(line) => format!("{}:{line}", hit.name),
                    None => hit.name.clone(),
                };
                let room = self.row_letters(0.);
                let selector = format!("hit-{name}");
                let row = match hit.text.as_deref().map(str::trim) {
                    // A hit in the text, under its file: its line's number
                    // and the line, what was found in it marked.
                    Some(text) => {
                        let query = self.find.as_ref().map_or("", |f| f.query.trim());
                        // A line that fits is shown whole.
                        let fits = text.chars().count() + 6 <= room;
                        let text = &*if fits {
                            text.into()
                        } else {
                            lead_to_found(text, query)
                        };
                        let marked: Vec<_> = crate::store::find::in_text(text, query)
                            .into_iter()
                            .map(|r| {
                                (
                                    r,
                                    gpui::HighlightStyle {
                                        color: Some(t.text),
                                        background_color: Some(t.accent_light()),
                                        ..Default::default()
                                    },
                                )
                            })
                            .collect();
                        // Known by what it found, not its place: hits
                        // arrive while a click is pressed.
                        let id = format!("hit-{}-{:?}", hit.path, hit.line);
                        pane::row(t, SharedString::from(id), picked)
                            .h(px(size::ROW))
                            .pl(px(size::ROW_PAD - size::ROW_INSET + DISCLOSURE))
                            .child(
                                div()
                                    .flex_none()
                                    .min_w(px(size::COUNT * 2.))
                                    .text_size(px(size::SMALL))
                                    .text_color(t.dim)
                                    .child(hit.line.map(|l| l.to_string()).unwrap_or_default()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_color(t.text2)
                                    .font_weight(gpui::FontWeight::NORMAL)
                                    .child(
                                        gpui::StyledText::new(SharedString::from(text.to_owned()))
                                            .with_highlights(marked),
                                    ),
                            )
                    }
                    None => self.file_row(
                        t,
                        SharedString::from(format!("hit-{i}")),
                        Pick::Hit(i),
                        picked,
                        &name,
                        Some(("", &place)),
                        room,
                        None,
                        cx,
                    ),
                };
                row.debug_selector(move || selector.clone())
                    .tooltip(kit::tip(hit.path.clone()))
                    .on_popup(
                        MouseButton::Right,
                        // A line inside a file is renamed in its file's
                        // heading, where the name is.
                        self.menu_at(
                            match hit.line {
                                Some(_) => Pick::HitFile(hit.path.clone()),
                                None => Pick::Hit(i),
                            },
                            self.here(&hit.path),
                            false,
                            cx,
                        ),
                    )
                    .on_click(self.on_row(
                        move |p, _, w, cx| {
                            p.set_pick(Pick::Hit(i), cx);
                            p.activate(w, cx);
                        },
                        cx,
                    ))
                    .into_any_element()
            }
            Line::InText(quoted) => pane::row(t, "files-in-text", picked)
                .h(px(size::ROW))
                .debug_selector(|| "files-in-text".into())
                .tooltip(kit::tip("Enter looks inside every file here"))
                .child(pane::cell(format!("Look for {quoted} inside them")).text_color(t.text2))
                .on_click(cx.listener(|p, _, w, cx| {
                    p.set_pick(Pick::InText, cx);
                    p.activate(w, cx);
                }))
                .into_any_element(),
            Line::Node(row) => self.tree_row(row, picked, t, cx),
            Line::Group(folder, newest) => self.group_row(folder, newest, picked, t, cx),
            Line::HitFile(path, n) => {
                let name = paths::base_name(&path).to_owned();
                let folder = paths::shown(&self.tree.roots, &paths::parent(&path));
                let room = self.row_letters(0.).saturating_sub(4);
                let selector = format!("hit-file-{name}");
                let open = path.clone();
                self.file_row(
                    t,
                    SharedString::from(format!("hit-file-{path}")),
                    Pick::HitFile(path.clone()),
                    picked,
                    &name,
                    Some(("", &folder)),
                    room,
                    Some(n.to_string()),
                    cx,
                )
                .debug_selector(move || selector.clone())
                .tooltip(kit::tip(path.clone()))
                .on_popup(
                    MouseButton::Right,
                    self.menu_at(Pick::HitFile(path.clone()), self.here(&path), false, cx),
                )
                .on_click(self.on_row(
                    move |p, e: &gpui::ClickEvent, w, cx| {
                        p.set_pick(Pick::HitFile(open.clone()), cx);
                        p.activate_as(e.click_count() > 1, w, cx);
                    },
                    cx,
                ))
                .into_any_element()
            }
            Line::Go(line, words) => pane::row(t, "files-go-line", picked)
                .h(px(size::ROW))
                .debug_selector(|| "files-go-line".into())
                .child(pane::cell(words))
                .on_click(cx.listener(move |p, _, w, cx| {
                    p.set_pick(Pick::Go(line), cx);
                    p.activate(w, cx);
                }))
                .into_any_element(),
            Line::Symbol(sym) => {
                let line = sym.line;
                let selector = format!("files-symbol-{}", sym.name);
                pane::row(t, SharedString::from(format!("symbol-{line}")), picked)
                    .h(px(size::ROW))
                    .debug_selector(move || selector.clone())
                    .child(div().flex_none().w(px(sym.depth as f32 * INDENT)))
                    .child(
                        div()
                            .flex_none()
                            .min_w(px(size::COUNT * 3.))
                            .text_size(px(size::SMALL))
                            .text_color(t.dim)
                            .child(sym.kind),
                    )
                    .child(pane::cell(sym.name.clone()))
                    .child(pane::meta(t, (line + 1).to_string(), None))
                    .on_click(cx.listener(move |p, _, w, cx| {
                        p.set_pick(Pick::Symbol(line), cx);
                        p.activate(w, cx);
                    }))
                    .into_any_element()
            }
        }
    }

    /// A file's row: its name shortened in the middle to `room` letters,
    /// its location or rename in dim after it while there is room, and `age`.
    #[allow(clippy::too_many_arguments)]
    fn file_row(
        &self,
        t: &Theme,
        id: SharedString,
        pick: Pick,
        picked: bool,
        name: &str,
        detail: Option<(&str, &str)>,
        room: usize,
        age: Option<String>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        if self.rename_place() == Some(RenameIn::Line(pick)) {
            return pane::row(t, id, picked)
                .h(px(size::ROW))
                .child(self.name_field_in_row(cx));
        }
        let shown = pane::middle(name, room);
        let left = room.saturating_sub(shown.chars().count() + 1);
        pane::row(t, id, picked)
            .h(px(size::ROW))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap(px(size::HEAD_GAP))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(div().flex_none().child(shown))
                    .children(detail.filter(|_| left >= 4).map(|(prefix, path)| {
                        // Small letters: more of them fit. Shortened in its
                        // middle, a folder keeps its root and its nearest
                        // folders, the parts that tell two hits apart.
                        let fit = (left as f32 * size::TEXT / size::SMALL) as usize;
                        let path = pane::middle(path, fit.saturating_sub(prefix.len()));
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(px(size::SMALL))
                            .text_color(t.dim)
                            .font_weight(gpui::FontWeight::NORMAL)
                            .child(format!("{prefix}{path}"))
                    })),
            )
            .children(age.map(|a| pane::meta(t, a, None)))
    }

    fn tree_row(&self, row: Row, picked: bool, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let indent = row.depth as f32 * INDENT;
        let room = self.row_letters(indent + DISCLOSURE);
        let reading = self
            .opened
            .as_ref()
            .is_some_and(|o| o.path == row.path && o.node == self.tree.node);
        let path = row.path.clone();
        let folder = row.folder;
        let selector = format!("file-row-{}", row.name);
        let id = format!("node-{}", row.path);
        let state = self.states.get(&row.path).copied();
        let holds = row.folder && self.holding.contains(&row.path);
        let state_colour = state.map(|s| state_colour(t, s));
        let disclosure = match (row.folder, row.open) {
            (true, true) => "▾",
            (true, false) => "▸",
            _ => "",
        };
        let line = pane::row(t, SharedString::from(id), picked)
            .h(px(size::ROW))
            .gap_0()
            .debug_selector(move || selector.clone())
            .when(reading && !picked, |r| r.text_color(t.text))
            .when(picked, |r| {
                let id = format!("picked-{}", row.name);
                r.child(div().absolute().debug_selector(move || id))
            })
            .child(div().flex_none().w(px(indent)))
            .child(
                div()
                    .flex_none()
                    .w(px(DISCLOSURE))
                    .text_size(px(size::SMALL))
                    .text_color(t.dim)
                    .child(disclosure),
            )
            .child(
                if self.rename_place() == Some(RenameIn::Line(Pick::Node(row.path.clone()))) {
                    self.name_field_in_row(cx).into_any_element()
                } else {
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .when_some(state_colour, |d, c| d.text_color(c))
                        .when(state == Some('D'), |d| d.line_through())
                        .child(pane::middle(&row.name, room.saturating_sub(2)))
                        .into_any_element()
                },
            )
            .when(row.reading, |r| r.child(pane::meta(t, "…", None)))
            .when_some(state, |r, s| {
                let selector = format!("state-{}-{}", row.name, s);
                r.child(
                    pane::meta(t, state_word(s), state_colour)
                        .debug_selector(move || selector.clone()),
                )
            })
            .when(holds, |r| {
                r.child(
                    div()
                        .flex_none()
                        .size(px(size::DOT - 2.))
                        .rounded_full()
                        .bg(t.needs),
                )
            })
            .when(folder, |r| {
                let destination = self.here(&path);
                r.on_drop(cx.listener(move |p, dropped: &gpui::ExternalPaths, _, cx| {
                    p.upload_paths(destination.clone(), dropped.paths(), cx);
                    cx.stop_propagation();
                }))
            })
            // A file goes where it is dragged as itself: Send attaches it.
            .when(!folder, |r| {
                let file = NodeFile {
                    node: NodeId(self.tree.node.clone()),
                    path: path.clone(),
                };
                r.on_drag(file, |file, _, _, cx| cx.new(|_| file.clone()))
            });
        line.on_popup(
            MouseButton::Right,
            self.menu_at(Pick::Node(path.clone()), self.here(&path), folder, cx),
        )
        .on_click(self.on_row(
            move |p, e: &gpui::ClickEvent, w, cx| {
                w.focus(&p.focus, cx);
                p.set_pick(Pick::Node(path.clone()), cx);
                // A click on a folder opens or closes it; a file
                // previews, and a second click keeps it open.
                if folder && e.click_count() > 1 {
                    return;
                }
                p.activate_as(e.click_count() > 1, w, cx);
            },
            cx,
        ))
        .into_any_element()
    }

    /// What a click on a row of the list does: nothing once the list shows
    /// another node, whose row that is not.
    fn on_row<E: 'static>(
        &self,
        act: impl Fn(&mut Self, &E, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl Fn(&E, &mut Window, &mut gpui::App) + 'static {
        let node = self.tree.node.clone();
        cx.listener(move |p, e: &E, w, cx| {
            if p.tree.node == node {
                act(p, e, w, cx)
            }
        })
    }

    /// The menu of a file or folder, from its line `from`, where a rename
    /// edits it.
    fn menu_at(
        &self,
        from: Pick,
        key: Key,
        folder: bool,
        cx: &mut Context<Self>,
    ) -> impl Fn(Spot, &mut Window, &mut gpui::App) + 'static {
        let me = cx.weak_entity();
        move |spot, window, cx| {
            let _ = me.update(cx, |p, cx| {
                window.focus(&p.focus, cx);
                p.row_menu(key.clone(), folder, spot, Some(from.clone()), cx);
            });
            cx.stop_propagation();
        }
    }

    /// The field a name is given in: Enter keeps it, Esc lets it go, and
    /// a rename is also kept by a click elsewhere.
    fn name_field(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let field = div()
            .id("files-name")
            .debug_selector(|| "files-name".into());
        if matches!(self.naming, Some(Naming::Rename(_))) {
            return field.child(self.name_edit.clone());
        }
        field
            .on_key_down(cx.listener(|page, e: &gpui::KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" {
                    page.stop_naming(w, cx);
                    cx.stop_propagation();
                }
            }))
            .child(self.name_field.clone())
    }

    /// The name field in a line of the list: a press in it selects text
    /// instead of picking or opening the line.
    fn name_field_in_row(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        self.name_field(cx)
            .flex_1()
            .min_w_0()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
    }

    /// Where the name being renamed is edited: the line or the viewer it
    /// was asked from while it shows the name, else the list's head.
    fn rename_place(&self) -> Option<RenameIn> {
        let Some(Naming::Rename(path)) = &self.naming else {
            return None;
        };
        match &self.naming_in {
            Some(RenameIn::Line(
                Pick::Node(_) | Pick::Recent(_) | Pick::HitFile(_) | Pick::Hit(_),
            )) => self.naming_in.clone(),
            Some(RenameIn::Viewer)
                if self
                    .opened
                    .as_ref()
                    .is_some_and(|o| o.path == *path && o.node == self.naming_on) =>
            {
                Some(RenameIn::Viewer)
            }
            _ => None,
        }
    }

    /// The list's head: the find (or a new file's or folder's name) and
    /// New. In the panel it stands in the panel's header.
    fn list_head(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let in_head = self.naming.is_some() && self.rename_place().is_none();
        let field = match in_head {
            true => self.name_field(cx),
            false => div()
                .id("files-search")
                .debug_selector(|| "files-search".into())
                .on_key_down(
                    cx.listener(|page, e: &gpui::KeyDownEvent, w, cx| page.search_key(e, w, cx)),
                )
                .child(self.query.clone()),
        };
        let mut head = if self.is_panel && !self.palette {
            panel_row().child(div().flex_1().min_w_0().child(field))
        } else {
            pane::list_head(t, Some(field.into_any_element()))
        }
        .child(measure(self.list_room.clone()));
        if let Some(naming) = self.naming.as_ref().filter(|_| in_head) {
            head = head.child(
                pane::act(t, "files-name-apply", naming.verb())
                    .debug_selector(|| "files-name-apply".into())
                    .on_click(cx.listener(|p, _, w, cx| p.apply_naming(w, cx))),
            );
        } else if self.tree.writable() && !self.palette {
            head = head.child(
                pane::act(t, "files-new", "New")
                    .debug_selector(|| "files-new".into())
                    .tooltip(kit::tip(
                        "A file, a folder or an upload, in the folder picked",
                    ))
                    .on_popup(
                        MouseButton::Left,
                        self.host.menu_from(self.me.clone(), |p, _, _| {
                            p.tree
                                .folder_here()
                                .map_or(vec![], |f| p.new_menu(p.here(f)))
                        }),
                    ),
            );
        }
        head
    }

    /// The list column: its head ([`Self::list_head`]); under it the
    /// lines, where a rename is made.
    fn list_column(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let head = if self.is_panel && !self.palette {
            div()
        } else {
            self.list_head(t, cx)
        };
        let n = lines(self).len();
        let body = pane::long_list(
            "files-list",
            n,
            &self.list_scroll,
            cx.processor(|p, range: std::ops::Range<usize>, _, cx| {
                let t = theme(cx).clone();
                let all = lines(p);
                range
                    .filter_map(|at| all.get(at).cloned())
                    // Each row takes the list's whole width.
                    .map(|line| {
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .child(p.line(line, &t, cx))
                            .into_any_element()
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .flex_1()
        .debug_selector(|| "files-list".into());
        let drop_into = self.tree.folder_here().map(|f| self.here(f));
        let is_away = self.host.is_offline(&self.tree.node, cx);
        let side = (!self.is_panel && !self.palette).then(|| self.side_switch(t, cx));
        let page = cx.entity().downgrade();
        let nodes = kit::node_choice(
            t,
            "files-node",
            &self.host.followed(cx),
            &self.tree.node,
            move |node, window, cx| {
                let _ = page.update(cx, |page, cx| page.choose_node(node.as_str(), window, cx));
            },
        )
        .map(|row| row.px(px(size::ROW_PAD)).pb(px(size::HEAD_GAP)));
        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .children(nodes)
            .children(side)
            .child(body.when(is_away, |list| list.opacity(fade::AWAY)));
        pane::list_frame(t, head, body)
            .when(self.is_panel, |l| l.flex_1().min_w_0().border_r_0())
            .on_drop(cx.listener(move |p, dropped: &gpui::ExternalPaths, _, cx| {
                if let Some(folder) = drop_into.clone() {
                    p.upload_paths(folder, dropped.paths(), cx);
                    cx.stop_propagation();
                }
            }))
    }

    /// The viewer's head: the file's folder dim and its name, Send, then
    /// what can be done with it now. In the panel it stands in the panel's
    /// header.
    fn viewer_head(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let mut head = if self.is_panel {
            panel_row()
        } else {
            pane::head(t).h(px(size::CONTROL + size::HEAD_GAP))
        }
        .relative()
        .child(measure(self.head_room.clone()));
        if !self.is_panel {
            head = head.children(self.head_lead(t, cx));
        }
        let Some(o) = &self.opened else {
            return head.child(div().flex_1());
        };
        // A narrow header leaves out the picture's pixel size and 1:1, then
        // the percentage, then the zoom steps; the name gives way in the
        // middle, keeping its extension.
        let narrow = self.head_room.get().map_or(0, |w| {
            HEAD_NARROW.iter().filter(|&&at| w < at).count() as u8
        });
        let room = self.name_room.get().map(letters);
        let name = room.map_or(o.name.clone(), |n| paths::elide_name(&o.name, n));
        let folder = paths::parent(&o.path);
        let folder_fits = room.is_none_or(|n| n >= o.name.chars().count() + 12);
        head = head.child(
            div()
                .id("opened-name")
                .flex_1()
                .min_w_0()
                .relative()
                .flex()
                .overflow_hidden()
                .whitespace_nowrap()
                .tooltip(kit::tip(o.path.clone()))
                .debug_selector({
                    let id = format!("file-view-{}", o.name);
                    move || id.clone()
                })
                .child(measure(self.name_room.clone()))
                .on_popup(MouseButton::Right, self.path_menu(o.key(), false))
                .items_center()
                .when(!folder.is_empty() && folder_fits, |d| {
                    d.child(self.crumbs(&(o.node.clone(), folder.clone()), t))
                })
                .child(if self.rename_place() == Some(RenameIn::Viewer) {
                    self.name_field(cx).flex_1().min_w_0().into_any_element()
                } else {
                    div()
                        .flex_none()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(name)
                        .into_any_element()
                })
                .children(self.symbol_crumb(t, cx)),
        );
        for (forward, id, label, tip) in [
            (false, "media-prev", "‹", "Previous media (Left)"),
            (true, "media-next", "›", "Next media (Right)"),
        ] {
            if let Some(next) = self.media_neighbor(forward) {
                head = head.child(
                    pane::act(t, id, label)
                        .debug_selector(move || id.into())
                        .tooltip(kit::tip(tip))
                        .on_click(
                            cx.listener(move |p, _, w, cx| p.open_as(next.clone(), false, w, cx)),
                        ),
                );
            }
        }
        let text = matches!(o.show, Show::Text { .. });
        let dirty = self.drafts.contains_key(&o.key());
        let offline = self.offline(&o.node, cx);
        let has_read = !matches!(o.show, Show::Reading | Show::Failed(_) | Show::Media(_));
        if let Some(offline) = offline.clone().filter(|_| has_read || dirty) {
            let (words, why) = if dirty {
                ("Unsaved, kept here", "Save it when the device is back.")
            } else {
                ("Kept here", "This is the file as last read.")
            };
            head = head.child(
                pane::meta(t, words, None)
                    .id("files-kept-here")
                    .debug_selector(|| "files-kept-here".into())
                    .tooltip(kit::tip(format!("{offline}. {why}"))),
            );
        }
        match o.on_disk {
            OnDisk::Changed if o.editing || dirty => {
                head = head.child(
                    pane::act(t, "files-changed-on-disk", "Changed on disk")
                        .debug_selector(|| "files-changed-on-disk".into())
                        .text_color(t.error)
                        .text_size(px(size::SMALL))
                        .tooltip(kit::tip("Show what changed"))
                        .on_click(cx.listener(|p, _, w, cx| p.see_theirs(w, cx))),
                );
            }
            OnDisk::Deleted if o.editing || dirty => {
                head = head.child(
                    pane::meta(t, "Deleted on disk", Some(t.error))
                        .debug_selector(|| "files-deleted-on-disk".into()),
                );
            }
            _ => {}
        }
        if o.editing {
            if o.on_disk != OnDisk::Same {
                // Said above.
            } else if (dirty && offline.is_none()) || o.saving.is_some() {
                head = head.child(
                    pane::meta(
                        t,
                        if o.saving.is_some() {
                            "Saving…"
                        } else {
                            "Unsaved"
                        },
                        None,
                    )
                    .debug_selector(|| "files-unsaved".into()),
                );
            }
            // Save stands out only while there is something to save, and a
            // device to save it on.
            let can_save = dirty && offline.is_none();
            head = head
                .child(
                    kit::button(
                        t,
                        "files-save",
                        "Save",
                        if can_save { Kind::Primary } else { Kind::Quiet },
                    )
                    .debug_selector(|| "files-save".into())
                    .tooltip(kit::tip("Save (Ctrl+S)"))
                    .when(!can_save, |b| b.opacity(fade::IDLE))
                    .on_click(cx.listener(|p, _, w, cx| {
                        if p.sees_theirs() {
                            p.save_both(w, cx)
                        } else {
                            // A press on the head took the keyboard.
                            if p.focus.is_focused(w) {
                                ahjo_app_kit::widgets::code::Code::focus(&p.code, w, cx);
                            }
                            p.save(cx)
                        }
                    })),
                )
                .child(
                    pane::act(t, "files-discard", if dirty { "Discard" } else { "Done" })
                        .debug_selector(|| "files-discard".into())
                        .tooltip(kit::tip("Esc"))
                        .on_click(cx.listener(|p, _, w, cx| p.discard(w, cx))),
                );
            return head;
        }
        head = head.children(self.change_count(t, cx));
        if narrow < 1 {
            head = head.children(self.provenance(&o.key(), t, cx));
        }
        // In the panel Open in Files takes the head's end, so Send is short
        // there; a text file keeps it, which sends the lines selected.
        if narrow < 3 || !self.is_panel || text {
            head = head.child(
                pane::act(
                    t,
                    "files-send",
                    if self.is_panel {
                        "Send"
                    } else {
                        "Send to session"
                    },
                )
                .debug_selector(|| "files-send".into())
                .tooltip(kit::tip(if text {
                    "Send it, or the lines selected, to a session"
                } else {
                    "Send it to a session"
                }))
                .on_click(cx.listener(|p, _, _, cx| p.send(cx))),
            );
        }
        if let Some(zoom) = self.zoom_bar(t, narrow, cx) {
            head = head.child(zoom);
        }
        if o.diff.is_some() && !matches!(o.show, Show::Gone) {
            head = head.child(
                pane::act(
                    t,
                    "files-changes",
                    if o.diff_open { "File" } else { "Changes" },
                )
                .debug_selector(|| "files-changes".into())
                .tooltip(kit::tip(if o.diff_open {
                    "Back to the file"
                } else {
                    "Every change since the last commit, line by line"
                }))
                .on_click(cx.listener(|p, _, _, cx| p.toggle_diff(cx))),
            );
        }
        let page = store::kinds::kind(&o.name) == store::kinds::Kind::Html;
        if page && !dirty && !matches!(o.show, Show::Failed(_) | Show::Gone) {
            let running = self.runs_page();
            head = head.child(
                pane::act(t, "files-source", if running { "Source" } else { "Page" })
                    .debug_selector(|| "files-source".into())
                    .tooltip(kit::tip(if running {
                        "Its source, as text"
                    } else {
                        "The page, running"
                    }))
                    .on_click(cx.listener(|p, _, w, cx| p.toggle_source(w, cx))),
            );
        }
        // Opened at a line, Markdown and JSON show their own text: the way
        // back to how they read.
        let laid_out = o.pretty.is_some();
        let read = laid_out
            || matches!(
                o.show,
                Show::Text {
                    markdown: Some(_),
                    ..
                }
            );
        if o.source && read && !dirty && !o.diff_open {
            head = head.child(
                pane::act(
                    t,
                    "files-source",
                    if laid_out { "Formatted" } else { "Page" },
                )
                .debug_selector(|| "files-source".into())
                .tooltip(kit::tip(if laid_out {
                    "Laid out for reading"
                } else {
                    "The page, as it reads"
                }))
                .on_click(cx.listener(|p, _, w, cx| p.toggle_source(w, cx))),
            );
        }
        if o.editable() {
            head = head.child(
                pane::act(t, "files-edit", "Edit")
                    .debug_selector(|| "files-edit".into())
                    .on_click(cx.listener(|p, _, w, cx| p.edit(w, cx))),
            );
        } else if let Show::Text {
            part: Some(part), ..
        } = &o.show
        {
            head =
                head.child(pane::meta(t, part.says(), None).debug_selector(|| "files-part".into()));
        } else if text && !matches!(o.show, Show::Reading) {
            head = head.child(pane::meta(t, "Too large to edit here", None));
        }
        head = head.child(
            pane::act(t, "files-more", "\u{2026}")
                .debug_selector(|| "files-more".into())
                .tooltip(kit::tip("Long lines, and the file's menu"))
                .on_popup(
                    MouseButton::Left,
                    self.host
                        .menu_from(self.me.clone(), |p, _, cx| p.file_menu(cx)),
                ),
        );
        head
    }

    /// A decision the page waits on, on a line under the viewer's head.
    fn decision(&self, t: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let line = |words: String, acts: Vec<AnyElement>| {
            pane::asks(t, words, acts)
                .flex_none()
                .min_h(px(size::TAB_BAR))
                .px(px(size::HEAD_PAD))
                .border_b_1()
                .border_color(t.divider)
        };
        let deleted = self
            .opened
            .as_ref()
            .is_some_and(|o| o.on_disk == OnDisk::Deleted);
        // How to save it is asked once it is known whether the file changed
        // or went: each has its own buttons.
        let is_known = |q: &Question| {
            let o = self.opened.as_ref();
            *q != Question::Conflict || o.is_some_and(|o| o.see_due.is_none())
        };
        let asks = self.opened.as_ref().and_then(|o| o.asks);
        let asks = asks.filter(is_known);
        if asks == Some(Question::Conflict) && deleted {
            return Some(line(
                "It was deleted on disk since you began. Your edit is kept.".into(),
                vec![
                    kit::button(t, "conflict-restore", "Save it back", Kind::Primary)
                        .debug_selector(|| "conflict-restore".into())
                        .on_click(cx.listener(|p, _, w, cx| {
                            p.settle_conflict(crate::open::Write::Restore, w, cx)
                        }))
                        .into_any_element(),
                    pane::act(t, "conflict-cancel", "Keep editing")
                        .on_click(cx.listener(|p, _, w, cx| p.cancel_conflict(w, cx)))
                        .into_any_element(),
                ],
            ));
        }
        if asks == Some(Question::Conflict) {
            let o = self.opened.as_ref()?;
            let seeing = o.sees();
            let ready = seeing.is_some_and(|s| s.merge.is_settled());
            let words = seeing.map_or_else(|| merge::began(ON_DISK), |s| s.says.clone());
            let copy = kit::button(
                t,
                "conflict-copy",
                "Save as a copy",
                if ready { Kind::Quiet } else { Kind::Primary },
            )
            .debug_selector(|| "conflict-copy".into())
            .on_click(
                cx.listener(|p, _, w, cx| p.settle_conflict(crate::open::Write::Copy, w, cx)),
            );
            let steps = seeing.and_then(|s| self.theirs_steps(t, s, cx));
            let mut acts: Vec<AnyElement> = steps
                .into_iter()
                .map(IntoElement::into_any_element)
                .collect();
            acts.extend(merge::choices(
                t,
                ready,
                Some(copy.into_any_element()),
                o.theirs.is_some(),
                &self.on_theirs(cx),
            ));
            return Some(line(words, acts));
        }
        if asks == Some(Question::Discard) {
            return Some(line(
                match &self.opened {
                    Some(o) => format!("Discard your changes to {}?", o.name),
                    None => "Discard your changes?".into(),
                },
                vec![
                    kit::button(t, "files-confirm-discard", "Discard", Kind::Primary)
                        .debug_selector(|| "files-confirm-discard".into())
                        .on_click(cx.listener(|p, _, w, cx| p.discard(w, cx)))
                        .into_any_element(),
                    pane::act(t, "files-keep-editing", "Keep editing")
                        .debug_selector(|| "files-keep-editing".into())
                        .on_click(cx.listener(|p, _, w, cx| p.keep_editing(w, cx)))
                        .into_any_element(),
                ],
            ));
        }
        if let Some(name) = self.upload_conflict_name() {
            return Some(line(
                format!("{name} is already there."),
                vec![
                    kit::button(t, "upload-replace", "Replace", Kind::Primary)
                        .debug_selector(|| "upload-replace".into())
                        .on_click(cx.listener(|p, _, _, cx| p.resolve_upload(Some(true), cx)))
                        .into_any_element(),
                    pane::act(t, "upload-keep", "Keep both")
                        .debug_selector(|| "upload-keep".into())
                        .on_click(cx.listener(|p, _, _, cx| p.resolve_upload(Some(false), cx)))
                        .into_any_element(),
                    pane::act(t, "upload-cancel", "Skip")
                        .on_click(cx.listener(|p, _, _, cx| p.resolve_upload(None, cx)))
                        .into_any_element(),
                ],
            ));
        }
        None
    }

    fn viewer_body(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(o) = &self.opened else {
            return pane::vacant(
                t,
                "Choose a file to read it, or find one by name with Ctrl+P.",
                None,
            )
            .into_any_element();
        };
        if let Some(seeing) = o.sees().cloned() {
            let view = self.theirs_view(seeing, cx);
            return self.with_outline(t, view, cx);
        }
        if o.diff_open
            && let Some(sides) = o.sides.clone()
        {
            let truncated = o.diff.as_ref().is_some_and(|d| d.truncated);
            return self.diff_view(t, sides, truncated, cx);
        }
        if self.runs_page() || self.plays_inside() {
            return self.live_page(t, cx);
        }
        match &o.show {
            Show::Reading => pane::empty(t, "Reading…", None).into_any_element(),
            Show::Failed(why) => div()
                .p(px(size::PAD))
                .debug_selector(|| "files-failed".into())
                .child(kit::note(t, why.clone(), Some(t.error)))
                .into_any_element(),
            Show::Gone => pane::empty(t, "Deleted since the last commit", None).into_any_element(),
            Show::Not(why) => {
                pane::empty(t, why.clone(), Some(self.here_or_download(t, cx))).into_any_element()
            }
            Show::Picture { image, natural } => self.picture(image, *natural, cx),
            Show::Media(kind) => {
                let why = o.cannot_show.clone().unwrap_or_else(|| {
                    match kind {
                        store::kinds::Kind::Pdf => "It shows in this computer's own reader",
                        store::kinds::Kind::Model => "It turns in this computer's own 3D viewer",
                        _ => "It plays in this computer's own player",
                    }
                    .into()
                });
                pane::empty(t, why, Some(self.here_or_download(t, cx))).into_any_element()
            }
            Show::Text {
                markdown: Some(rendering),
                ..
            } if !o.editing && !o.source && !self.drafts.contains_key(&o.key()) => {
                self.markdown_body(t, &rendering.blocks, cx)
            }
            Show::Text { .. }
                if o.pretty.is_some()
                    && !o.editing
                    && !o.source
                    && !self.drafts.contains_key(&o.key()) =>
            {
                div()
                    .size_full()
                    .debug_selector(|| "files-json-formatted".into())
                    .child(self.pretty_code.clone())
                    .into_any_element()
            }
            Show::Text { .. } => {
                let selector = format!("files-code-top-{}", self.code.read(cx).top_line() + 1);
                let code = div()
                    .size_full()
                    .debug_selector(move || selector.clone())
                    .child(self.code.clone())
                    .into_any_element();
                self.with_outline(t, code, cx)
            }
        }
    }

    /// The open file's own program, and Download: for a file the app does
    /// not show.
    fn here_or_download(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(o) = &self.opened else {
            return div().into_any_element();
        };
        let node = NodeId(o.node.clone());
        let path = o.path.clone();
        div()
            .flex()
            .items_center()
            .gap(px(size::HEAD_GAP))
            .child(
                kit::button(
                    t,
                    "files-open-here",
                    crate::outside::OPEN_HERE,
                    Kind::Primary,
                )
                .debug_selector(|| "files-open-here".into())
                .on_click(cx.listener({
                    let (node, path) = (node.clone(), path.clone());
                    move |p, _, _, cx| p.open_here(node.clone(), path.clone(), cx)
                })),
            )
            .child(
                pane::act(t, "viewer-download", "Download")
                    .debug_selector(|| "viewer-download".into())
                    .on_click(cx.listener(move |p, _, _, cx| {
                        p.download_path(node.clone(), path.clone(), cx)
                    })),
            )
            .into_any_element()
    }

    /// The open web page, running, or the open sound, video, PDF or 3D
    /// model, playing or shown (ADR 0006): inside the window where the system has a web view the
    /// app can lay there; a page else in the system's browser, opened when
    /// the file was.
    pub(crate) fn live_page(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(opened) = &self.opened else {
            return div().into_any_element();
        };
        let media = match opened.show {
            Show::Media(kind) => Some(kind),
            _ => None,
        };
        let source = |page: &Self, cx: &mut Context<Self>| {
            if media.is_some() {
                return page.here_or_download(t, cx);
            }
            pane::act(t, "files-live-source", "Source")
                .debug_selector(|| "files-live-source".into())
                .on_click(cx.listener(|p, _, w, cx| p.toggle_source(w, cx)))
                .into_any_element()
        };
        let reach = self.host.reach(cx);
        if !ahjo_app_kit::web_view::SHOWS_INSIDE {
            let local = reach.is_some_and(|r| r.on_this_computer(&opened.node));
            return pane::empty(
                t,
                if local {
                    "It runs in this computer's browser, opened beside Ahjo"
                } else {
                    "It runs inside Ahjo on Windows; this computer's browser cannot reach that device's folder"
                },
                Some(source(self, cx)),
            )
            .debug_selector(|| "files-live-outside".into())
            .into_any_element();
        }
        if let Some(e) = self.web.failed() {
            return pane::empty(
                t,
                format!("The page did not open here: {}", e.message),
                Some(source(self, cx)),
            )
            .into_any_element();
        }
        let Some(reach) = reach else {
            return div().into_any_element();
        };
        let folder = paths::parent(&opened.path);
        let bg = gpui::Rgba::from(t.bg);
        let bg = format!(
            "#{:02x}{:02x}{:02x}",
            (bg.r * 255.).round() as u8,
            (bg.g * 255.).round() as u8,
            (bg.b * 255.).round() as u8
        );
        let url = match media {
            Some(store::kinds::Kind::Model) => self.served.show_model(
                &opened.node,
                &folder,
                &opened.name,
                opened.open_id,
                &bg,
                reach,
            ),
            Some(kind @ (store::kinds::Kind::Audio | store::kinds::Kind::Video)) => {
                self.served.play(
                    &opened.node,
                    &folder,
                    &opened.name,
                    opened.open_id,
                    kind == store::kinds::Kind::Audio,
                    &bg,
                    reach,
                )
            }
            _ => self
                .served
                .serve(&opened.node, &folder, &opened.name, reach),
        };
        let key = ahjo_app_kit::keys_file::first("files.panel", cx);
        self.web
            .panel_key(key.filter(|_| self.is_panel && self.host.shortcuts_on(cx)));
        let live = self.served.clone();
        let focus = self.focus.clone();
        let said = self.said.clone();
        div()
            .size_full()
            .debug_selector(|| "files-live-page".into())
            .child(
                self.web
                    .element(url, move || crate::media::setup(live, focus, said)),
            )
            .into_any_element()
    }

    /// Whether the file shows as text set to a reading width: Markdown,
    /// rendered.
    pub(crate) fn reading(&self) -> bool {
        self.opened.as_ref().is_some_and(|o| {
            matches!(
                o.show,
                Show::Text {
                    markdown: Some(_),
                    ..
                }
            ) && !o.editing
                && !o.source
                && !self.drafts.contains_key(&o.key())
        })
    }

    fn viewer(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let mut head = if self.is_panel {
            div()
        } else {
            self.viewer_head(t, cx)
        };
        if self.reading() {
            // Over the centred text the head keeps its words in line with it.
            head = head.px(px(size::PAD));
        }
        let body = div()
            .when(
                self.opened
                    .as_ref()
                    .is_some_and(|o| crate::store::kinds::browsable(&o.name) && !o.diff_open),
                |d| {
                    d.track_focus(&self.media_focus).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|p, _, w, cx| w.focus(&p.media_focus, cx)),
                    )
                },
            )
            .size_full()
            .flex()
            .flex_col()
            .children(self.closing_line(t, cx))
            .children(self.decision(t, cx).filter(|_| !self.is_panel))
            .children(self.infile_bar(t, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(self.viewer_body(t, cx))
                    .child(self.zoom_catch(cx)),
            );
        let tabs = (!self.is_panel).then(|| {
            div()
                .flex_none()
                .flex()
                .children(self.side_show(t, cx))
                .child(div().flex_1().min_w_0().child(self.tab_strip(t, cx)))
        });
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .children(tabs)
            .child(
                pane::detail_frame(head, body)
                    .flex_1()
                    .min_h_0()
                    .debug_selector(|| "files-viewer".into()),
            )
    }
}

/// A head's row in the panel's header.
fn panel_row() -> Div {
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .items_center()
        .gap(px(size::HEAD_GAP))
}

impl ahjo_app_kit::panel::PanelView for FilesPage {
    fn label(&self, _: &gpui::App) -> gpui::SharedString {
        self.panel_label()
    }
    fn kept(&self, _: &gpui::App) -> Option<ahjo_app_kit::panel::Kept> {
        self.panel_kept()
    }
    fn head(&mut self, _: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx).clone();
        let head = if self.opened.is_some() {
            self.viewer_head(&t, cx)
        } else {
            self.list_head(&t, cx)
        };
        // Only saved contents cross to Files: an edit or a name being typed
        // stays where it is until it is done.
        let busy = self.opened.as_ref().is_some_and(|o| o.editing) || self.naming.is_some();
        head.when(!busy, |head| {
            head.child(
                pane::act(&t, "panel-to-files", "Open in Files")
                    .debug_selector(|| "panel-to-files".into())
                    .tooltip(kit::tip("Browse here in the Files tab"))
                    .on_click(cx.listener(|page, _, w, cx| page.open_in_files(w, cx))),
            )
        })
        .into_any_element()
    }
    fn may_close(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        self.may_close_panel_tab(cx)
    }
    fn focus(&self, cx: &gpui::App) -> Option<gpui::FocusHandle> {
        Some(self.keyboard(cx))
    }
}

impl Render for FilesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Its tab came forward again, by whatever way: what changed on disk
        // meanwhile is looked for.
        if self.is_panel {
            self.watch(window, cx);
        }
        self.do_what_waited(window, cx);
        self.release_pictures(window);
        self.no_node = self.tree.node.is_empty() && self.host.offline(cx);
        if self.newest_due {
            cx.defer_in(window, |page, window, cx| page.open_newest(window, cx));
        }
        if self.focus_file_due
            && !self
                .opened
                .as_ref()
                .is_some_and(|o| matches!(o.show, Show::Reading))
        {
            cx.defer_in(window, |page, window, cx| {
                // Unless the keyboard went elsewhere meanwhile.
                if page.focus_file_due && page.focus.is_focused(window) {
                    page.focus_file(window, cx);
                }
                page.focus_file_due = false;
            });
        }
        if self.theirs_focus.is_focused(window) && !self.sees_theirs() {
            // The view went, answered or because the file did.
            cx.defer_in(window, |page, window, cx| {
                window.focus(&page.keyboard(cx), cx);
            });
        }
        if self.theirs_focus_due {
            self.theirs_focus_due = false;
            // From the editor it stands in for, never from elsewhere.
            if self.code.read(cx).is_focused(window) {
                cx.defer_in(window, |page, window, cx| {
                    if page.sees_theirs() {
                        window.focus(&page.theirs_focus, cx);
                    }
                });
            }
        }
        if self.edit_due
            && !self
                .opened
                .as_ref()
                .is_some_and(|o| matches!(o.show, Show::Reading))
        {
            cx.defer_in(window, |page, window, cx| {
                // Unless the keyboard went elsewhere meanwhile.
                if std::mem::take(&mut page.edit_due) && page.focus.is_focused(window) {
                    page.edit(window, cx);
                }
            });
        }
        if self.find.as_ref().is_some_and(|f| f.open_first) {
            cx.defer_in(window, |page, window, cx| page.open_first_found(window, cx));
        }
        self.finding.set(
            !self.is_panel
                && (self.find.is_some()
                    || self.jump.is_some()
                    || self.query.read(cx).is_focused(window)),
        );
        let t = theme(cx).clone();
        let root = div()
            .debug_selector(|| "files-page".into())
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_modifiers_changed(cx.listener(Self::modifiers))
            .bg(t.bg)
            .text_color(t.text);
        if self.split_of.is_some() {
            return root
                .flex()
                .child(self.viewer(&t, cx))
                .children(self.switcher(&t));
        }
        if self.is_panel {
            // In the panel it is one column: the list, or one file, under
            // what the page waits on.
            let palette = self.palette.then(|| self.palette(&t, cx));
            return root
                .flex()
                .flex_col()
                .children(self.decision(&t, cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .child(if self.opened.is_some() {
                            self.viewer(&t, cx)
                        } else {
                            self.list_column(&t, cx)
                        }),
                )
                .children(palette);
        }
        let page = match self.side {
            Side::Hidden => self.reader_page(&t, cx),
            Side::Folders | Side::Changes => self.side_page(&t, window, cx),
        };
        root.child(page).children(self.switcher(&t))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_long_found_line_starts_a_little_before_its_find() {
        let line = "matches!(self.show, Show::Text { .. }) && self.saved.len() <= MAX_EDIT";
        let shown = super::lead_to_found(line, "MAX_EDIT");
        assert_eq!(shown, "\u{2026}ed.len() <= MAX_EDIT");
        assert_eq!(
            super::lead_to_found("short MAX_EDIT", "max_edit"),
            "short MAX_EDIT"
        );
        assert_eq!(super::lead_to_found("nothing", "zz"), "nothing");
    }
}
