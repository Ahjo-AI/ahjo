//! The launcher's Folder field as one module: what is typed, what the node
//! said about its folders and projects, the one lit row, and the folder a
//! launch takes. The view (`ui::folder_field`) draws [`Folder::shown`],
//! passes on the keys, the pointer and the node's answers, and asks the
//! node what [`Folder::wants`] names; every rule lives here.
//!
//! Two things are kept apart (ahjo-9exi):
//!
//! - **The lit row** is what Enter, Tab or a click would take. The pointer's
//!   motion, the wheel and the arrows move it, one highlight for every hand
//!   (AH63).
//! - **The chosen folder** ([`Folder::chosen`]) is where the launch goes and
//!   what the session is named after, and the launch button says it: the
//!   folder the field shows. A typed path is that path; a fragment is its
//!   best match; an empty field is the first folder offered, shown as the
//!   field's placeholder. Lighting a row never changes it; taking one does.
//!
//! Enter on a lit row that is not the chosen folder takes it, and the field
//! then shows it; Enter on the chosen folder launches there. A launch never
//! goes where the launcher did not show.

use crate::store::launch::{self, FolderList, Suggestion};
use ahjo_app_kit::widgets::pick::Highlight;
use ahjo_terminals_contract::commands::ProjectSummary;
use gpui::{point, px};

/// One folder listing, or the node's reason it could not be read.
struct Listing {
    node: String,
    dir: String,
    folders: Result<Vec<String>, String>,
}

/// Something the field needs the node to say.
#[derive(Debug, PartialEq)]
pub enum Want {
    /// The folders in `dir`.
    Folders { node: String, dir: String },
    /// Every project on the node.
    Projects { node: String },
}

/// What Enter does now.
#[derive(Debug, PartialEq)]
pub enum Enter {
    /// The lit row was not the chosen folder: it is now, and the field
    /// shows it. Nothing launches.
    Took,
    /// Launch in this folder, the chosen one.
    Launch(String),
}

/// The field as drawn.
pub struct Shown {
    pub label: &'static str,
    pub rows: Vec<Suggestion>,
    /// The lit row.
    pub lit: Option<usize>,
    /// The chosen folder's row, when it is listed.
    pub chosen: Option<usize>,
    /// What the list says when it holds nothing.
    pub note: String,
    /// Why the node could not say its projects, while they matter.
    pub failed: Option<String>,
    /// Rows of room the list takes.
    pub room: usize,
    /// What an empty field shows, dim: the folder it launches in.
    pub placeholder: String,
}

/// Rows the list shows at once, at most.
pub const ROWS: usize = 6;

#[derive(Default)]
pub struct Folder {
    /// The node paths are listed on, and the user they are listed for.
    node: String,
    user: String,
    /// The node's home folder for that user, when the node said.
    home: Option<String>,
    /// The field's text.
    value: String,
    /// Typing turns the list into suggestions; a folder picked, launched
    /// or left alone is not being typed.
    editing: bool,
    /// Typing has given the list its full room, which it keeps until the
    /// launcher starts afresh, so nothing moves as it fills.
    grown: bool,
    /// What the list offers before anything is typed, in the order first
    /// seen while the launcher is open.
    offered: Vec<String>,
    /// The first folder offered now, where an empty field launches: the
    /// latest launch moves it even while the rows keep their place.
    first: Option<String>,
    lit: Highlight<String>,
    /// The value the lit row was moved on: another value lights its own
    /// first row ([`launch::first_lit`]).
    lit_for: Option<String>,
    /// The folders read since the field took the keyboard, so a folder
    /// typed again, or one read ahead, lists at once.
    listings: Vec<Listing>,
    /// The (node, folder)s asked for and not answered yet.
    reading: Vec<(String, String)>,
    /// Every project on a node, as it last said them.
    projects: Option<(String, Vec<ProjectSummary>)>,
    /// Why a node last asked could not say its projects.
    projects_failed: Option<(String, String)>,
    /// The node whose projects were last asked for and not answered yet,
    /// and whether the node served now is to be asked.
    asking: Option<String>,
    ask_again: bool,
}

impl Folder {
    /// The field's text.
    pub fn value(&self) -> &str {
        &self.value
    }

    /// The lit row's highlight, for drawing its rows and their scroll.
    pub fn highlight(&self) -> &Highlight<String> {
        &self.lit
    }

    /// Where paths are listed and what is offered: the launcher's node and
    /// user now. Another node or user forgets what was read for the last.
    pub fn serve(&mut self, node: &str, user: &str, offered: Vec<String>, home: Option<String>) {
        if self.node != node || self.user != user {
            self.listings.clear();
            self.offered.clear();
            self.ask_again = true;
        }
        self.node = node.to_string();
        self.user = user.to_string();
        self.home = home;
        self.first = offered.first().cloned();
        // Rows in place while the launcher is open: new ones join the end
        // rather than move under the pointer.
        for folder in offered {
            if !self.offered.contains(&folder) {
                self.offered.push(folder);
            }
        }
    }

    /// The launcher starts afresh: the offered folders are read again.
    pub fn reset_recent(&mut self) {
        self.offered.clear();
        self.grown = false;
    }

    /// The user typed: the field holds `value`.
    pub fn typed(&mut self, value: &str) {
        self.value = value.to_string();
        self.editing = true;
        // The list keeps its height while you type, so rows do not jump
        // under the pointer; emptied, it is Recent again and only as tall
        // as what it holds.
        self.grown = !value.is_empty();
        self.lit.scroll().set_offset(point(px(0.), px(0.)));
    }

    /// The field was given `value`, not typed.
    pub fn write(&mut self, value: &str) {
        self.value = value.to_string();
        self.editing = false;
    }

    /// The field took the keyboard: folders and projects made since the
    /// last look show on this one. True when what stands there was not
    /// typed, so the first key replaces it, as in an address bar.
    pub fn focused(&mut self) -> bool {
        self.listings.clear();
        self.ask_again = true;
        !self.editing
    }

    /// The field lost the keyboard: the typing ends.
    pub fn left(&mut self) {
        self.editing = false;
    }

    /// The folder a launch takes, and the session is named after: a typed
    /// path, a fragment's best match, or the first folder offered.
    pub fn chosen(&self) -> String {
        // Only a fragment needs the rows it ranks.
        if launch::folder_problem(self.value.trim()).is_some() {
            self.chosen_in(&self.suggestions(&FolderList::Matching))
        } else {
            self.chosen_in(&[])
        }
    }

    /// [`Folder::chosen`], given the rows a fragment ranks.
    fn chosen_in(&self, matching: &[Suggestion]) -> String {
        let value = self.value.trim();
        if value.is_empty() {
            return self.default_folder();
        }
        if launch::folder_problem(value).is_none() {
            return value.to_string();
        }
        match matching.first() {
            Some(best) => best.path.clone(),
            None => value.to_string(),
        }
    }

    /// Where an empty field launches: the folder this device launched in
    /// last, else the node's first, else home.
    fn default_folder(&self) -> String {
        self.first.clone().unwrap_or_else(|| "~".into())
    }

    /// The node's projects' folders, as the node wrote them.
    pub fn projects(&self) -> Vec<&str> {
        self.node_projects()
            .iter()
            .map(|p| p.path.as_str())
            .collect()
    }

    pub fn shown(&self) -> Shown {
        let list = self.list();
        let rows = self.suggestions(&list);
        let lit = self.lit_row(&list, &rows);
        let chosen = match list {
            FolderList::Matching => self.chosen_in(&rows),
            _ => self.chosen(),
        };
        let chosen = rows.iter().position(|r| same(&r.path, &chosen));
        let failed = match list {
            FolderList::Inside { .. } => None,
            _ => self
                .failed()
                .map(|why| format!("Projects unavailable: {why}")),
        };
        Shown {
            label: match list {
                FolderList::Offered => "Recent",
                FolderList::Matching => "Matching",
                FolderList::Inside { .. } => "Folders",
            },
            note: self.note(&list),
            room: if self.grown {
                ROWS
            } else {
                rows.len().clamp(1, ROWS)
            },
            rows,
            lit,
            chosen,
            failed,
            placeholder: self.default_folder(),
        }
    }

    /// Up or Down: the lit row moves, and the list brings it into view.
    pub fn step(&mut self, down: bool) {
        let list = self.list();
        let rows = self.suggestions(&list);
        let lit = self.lit_row(&list, &rows);
        let next = launch::step(lit, rows.len(), down, &list);
        self.light(next.map(|i| rows[i].path.clone()));
    }

    /// The pointer moved onto `path`'s row, or the wheel brought it under
    /// the pointer: lit where it is. False when nothing changed.
    pub fn point(&mut self, path: &str) -> bool {
        let rows = self.suggestions(&self.list());
        if !rows.iter().any(|r| r.path == path) {
            return false;
        }
        let again = self.lit_for.as_deref() == Some(self.value.as_str());
        self.lit_for = Some(self.value.clone());
        self.lit.point(path.to_string()) || !again
    }

    /// Tab: the lit row, or the first, written out as it completes; None
    /// when it is written out already, and Tab goes on to the next field.
    pub fn tab(&mut self) -> Option<String> {
        let list = self.list();
        let rows = self.suggestions(&list);
        let row = rows.get(self.lit_row(&list, &rows).unwrap_or(0))?;
        // The folder is written out already: Tab is the way on, as
        // anywhere. A separator typed after it lists inside.
        if row.complete == self.value || row.path == self.value {
            return None;
        }
        let complete = row.complete.clone();
        self.typed(&complete);
        Some(complete)
    }

    /// A click on `path`'s row goes into its folder, as Tab does (AH63
    /// Q5 A): the value that lists what is in it, or None for a row gone.
    pub fn take(&mut self, path: &str) -> Option<String> {
        let rows = self.suggestions(&self.list());
        let row = rows.iter().find(|r| r.path == path)?;
        let inside = launch::inside_of(&row.complete);
        self.typed(&inside);
        self.grown = true;
        self.lit_for = None;
        Some(inside)
    }

    /// Enter: takes the lit row when it is not the chosen folder, else
    /// launches in the chosen folder, which the field then shows.
    pub fn enter(&mut self) -> Enter {
        let list = self.list();
        let rows = self.suggestions(&list);
        let chosen = self.chosen();
        if let Some(row) = self.lit_row(&list, &rows).map(|i| &rows[i])
            && !same(&row.path, &chosen)
        {
            let path = row.path.clone();
            self.typed(&path);
            self.light(Some(path));
            return Enter::Took;
        }
        if !self.value.trim().is_empty() {
            self.write(&chosen);
        }
        Enter::Launch(chosen)
    }

    /// What the field needs the node to say now, each asked once: the
    /// folder typed so far, the one folder the typing leads to, and the
    /// node's projects. The caller asks and hands each answer back.
    pub fn wants(&mut self) -> Vec<Want> {
        let mut wants = vec![];
        if self.node.is_empty() {
            return wants;
        }
        if self.ask_again && self.asking.as_deref() != Some(self.node.as_str()) {
            self.ask_again = false;
            self.asking = Some(self.node.clone());
            wants.push(Want::Projects {
                node: self.node.clone(),
            });
        }
        let FolderList::Inside { dir, segment } = self.list() else {
            return wants;
        };
        let ahead = self
            .listed(&dir)
            .and_then(|l| launch::leads_to(&dir, &segment, l.folders.as_deref().ok()?));
        for dir in std::iter::once(dir).chain(ahead) {
            let at = (self.node.clone(), dir);
            if self.listed(&at.1).is_none() && !self.reading.contains(&at) {
                self.reading.push(at.clone());
                wants.push(Want::Folders {
                    node: at.0,
                    dir: at.1,
                });
            }
        }
        wants
    }

    /// The node said what is in `dir`, or why it could not.
    pub fn listed_by(&mut self, node: &str, dir: &str, folders: Result<Vec<String>, String>) {
        self.reading.retain(|(n, d)| !(n == node && d == dir));
        self.listings.retain(|l| !(l.node == node && l.dir == dir));
        self.listings.push(Listing {
            node: node.to_string(),
            dir: dir.to_string(),
            folders,
        });
    }

    /// The node said its projects, or why it could not; a node that could
    /// not keeps what it said last, and the list says why.
    /// An answer for a node no longer served is dropped.
    pub fn projects_of(&mut self, node: &str, answer: Result<Vec<ProjectSummary>, String>) {
        if self.asking.as_deref() == Some(node) {
            self.asking = None;
        }
        if node != self.node {
            return;
        }
        match answer {
            Ok(projects) => {
                self.projects_failed = None;
                self.projects = Some((node.to_string(), projects));
            }
            Err(why) => self.projects_failed = Some((node.to_string(), why)),
        }
    }

    fn list(&self) -> FolderList {
        launch::folder_list(&self.value, self.editing)
    }

    fn node_projects(&self) -> &[ProjectSummary] {
        match &self.projects {
            Some((node, projects)) if *node == self.node => projects,
            _ => &[],
        }
    }

    fn failed(&self) -> Option<&str> {
        match &self.projects_failed {
            Some((node, why)) if *node == self.node => Some(why),
            _ => None,
        }
    }

    fn listed(&self, dir: &str) -> Option<&Listing> {
        self.listings
            .iter()
            .find(|l| l.node == self.node && l.dir == dir)
    }

    /// The rows for `list`, a project's ending in its note.
    fn suggestions(&self, list: &FolderList) -> Vec<Suggestion> {
        let projects = self.node_projects();
        let home = self.home.as_deref();
        let mut rows = match list {
            FolderList::Offered => self
                .offered
                .iter()
                .map(|p| Suggestion {
                    path: p.clone(),
                    complete: p.clone(),
                    ..Default::default()
                })
                .collect(),
            FolderList::Matching => {
                let paths: Vec<String> = projects.iter().map(|p| p.path.clone()).collect();
                launch::matching(&self.value, &launch::searched(&self.offered, &paths, home))
            }
            FolderList::Inside { dir, segment } => match self.listed(dir) {
                Some(l) => launch::inside(dir, segment, l.folders.as_deref().unwrap_or_default()),
                None => vec![],
            },
        };
        launch::note_projects(&mut rows, projects, home);
        rows
    }

    /// The lit row among `rows`: the one moved to on this value, while it
    /// is listed, or the list's own first.
    fn lit_row(&self, list: &FolderList, rows: &[Suggestion]) -> Option<usize> {
        if self.lit_for.as_deref() == Some(self.value.as_str()) {
            // Moved off every row on this value (Up above the first).
            let path = self.lit.lit()?;
            if let Some(i) = rows.iter().position(|r| r.path == *path) {
                return Some(i);
            }
        }
        // A path typed means that path, even where the list searches it
        // as a fragment (`~`): nothing is lit until a hand moves.
        launch::folder_problem(self.value.trim())?;
        launch::first_lit(list, rows.len())
    }

    /// Lights `path` for the value now, as the keys do.
    fn light(&mut self, path: Option<String>) {
        self.lit.set(path);
        self.lit_for = Some(self.value.clone());
    }

    fn note(&self, list: &FolderList) -> String {
        match list {
            FolderList::Offered => "Nothing recent".into(),
            FolderList::Matching => "No folder matches".into(),
            FolderList::Inside { dir, .. } => match self.listed(dir) {
                Some(Listing {
                    folders: Err(why), ..
                }) => why.clone(),
                Some(_) => "No folders here".into(),
                None => "Reading…".into(),
            },
        }
    }
}

/// One folder, written with or without its closing separator.
fn same(a: &str, b: &str) -> bool {
    a.trim_end_matches(['/', '\\']) == b.trim_end_matches(['/', '\\'])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> Folder {
        let mut f = Folder::default();
        f.serve(
            "rig",
            "",
            vec!["/srv/ahjo".into(), "~".into(), "/srv/games/korpi".into()],
            Some("/home/me".into()),
        );
        f
    }

    fn answer_all(f: &mut Folder, tree: &[(&str, &[&str])]) {
        for want in f.wants() {
            match want {
                Want::Folders { node, dir } => {
                    let found = tree
                        .iter()
                        .find(|(d, _)| *d == dir)
                        .map(|(_, names)| names.iter().map(|n| n.to_string()).collect());
                    f.listed_by(&node, &dir, found.ok_or_else(|| "missing".to_string()));
                }
                Want::Projects { node } => f.projects_of(&node, Ok(vec![])),
            }
        }
    }

    const TREE: &[(&str, &[&str])] = &[
        ("/srv/", &["ahjo", "games"]),
        ("/srv/ahjo/", &["areas", "engine", "kit"]),
    ];

    #[test]
    fn offered_folders_keep_their_place_while_the_launcher_is_open() {
        let mut f = Folder::default();
        f.serve("rig", "", vec!["/first".into(), "/second".into()], None);
        f.serve(
            "rig",
            "",
            vec!["/second".into(), "/first".into(), "/third".into()],
            None,
        );
        let paths: Vec<String> = f.shown().rows.into_iter().map(|r| r.path).collect();
        assert_eq!(paths, ["/first", "/second", "/third"]);
    }

    #[test]
    fn an_empty_field_launches_in_the_first_folder_offered() {
        let mut f = folder();
        assert_eq!(f.chosen(), "/srv/ahjo");
        // A launch elsewhere comes first; the rows stay where they were.
        f.serve(
            "rig",
            "",
            vec!["/srv/games/korpi".into(), "/srv/ahjo".into()],
            Some("/home/me".into()),
        );
        assert_eq!(f.chosen(), "/srv/games/korpi");
        assert_eq!(f.shown().rows[0].path, "/srv/ahjo");
        assert_eq!(Folder::default().chosen(), "~");
    }

    #[test]
    fn the_pointer_and_the_arrows_light_a_row_and_choose_nothing() {
        let mut f = folder();
        f.typed("/srv/ahjo/");
        answer_all(&mut f, TREE);
        assert_eq!(f.chosen(), "/srv/ahjo/");
        assert!(f.point("/srv/ahjo/engine"));
        assert!(!f.point("/srv/ahjo/engine"), "still on its row");
        let shown = f.shown();
        assert_eq!(shown.rows[shown.lit.unwrap()].path, "/srv/ahjo/engine");
        assert_eq!(f.chosen(), "/srv/ahjo/", "the pointer chose engine");
        f.step(true);
        assert_eq!(f.chosen(), "/srv/ahjo/", "Down chose kit");
        let shown = f.shown();
        assert_eq!(
            shown.rows[shown.lit.unwrap()].path,
            "/srv/ahjo/kit",
            "Down goes on from the row the pointer lit"
        );
    }

    #[test]
    fn enter_takes_a_lit_row_then_launches_where_the_field_shows() {
        let mut f = folder();
        f.typed("/srv/ahjo/");
        answer_all(&mut f, TREE);
        assert!(f.point("/srv/ahjo/engine"));
        assert_eq!(f.enter(), Enter::Took);
        assert_eq!(f.value(), "/srv/ahjo/engine");
        assert_eq!(f.chosen(), "/srv/ahjo/engine");
        assert_eq!(f.enter(), Enter::Launch("/srv/ahjo/engine".into()));
        // Nothing lit: Enter launches in the path typed.
        let mut f = folder();
        f.typed("/srv/ahjo/");
        answer_all(&mut f, TREE);
        assert_eq!(f.enter(), Enter::Launch("/srv/ahjo/".into()));
    }

    #[test]
    fn a_fragment_launches_in_its_best_match_at_once() {
        let mut f = folder();
        f.typed("kor");
        answer_all(&mut f, TREE);
        assert_eq!(f.chosen(), "/srv/games/korpi");
        let shown = f.shown();
        assert_eq!(shown.lit, shown.chosen, "the best match is lit and chosen");
        assert_eq!(f.enter(), Enter::Launch("/srv/games/korpi".into()));
        assert_eq!(
            f.value(),
            "/srv/games/korpi",
            "the field shows where it went"
        );
        // ~ is a path, not a fragment: Enter launches there, though the
        // list searches the folders under home for it.
        f.typed("~");
        assert_eq!(f.chosen(), "~");
        assert_eq!(f.shown().lit, None);
        assert_eq!(f.enter(), Enter::Launch("~".into()));
    }

    #[test]
    fn the_choice_does_not_hang_on_the_keyboard() {
        let mut f = folder();
        f.typed("kor");
        f.left();
        assert_eq!(
            f.chosen(),
            "/srv/games/korpi",
            "left, the fragment still means korpi"
        );
    }

    #[test]
    fn a_click_goes_into_its_folder_and_a_row_gone_takes_nothing() {
        let mut f = folder();
        f.typed("/srv/");
        answer_all(&mut f, TREE);
        assert_eq!(f.take("/srv/ahjo").as_deref(), Some("/srv/ahjo/"));
        assert_eq!(f.chosen(), "/srv/ahjo/");
        assert_eq!(f.take("/srv/gone"), None);
        assert_eq!(f.chosen(), "/srv/ahjo/");
    }

    #[test]
    fn listings_answer_in_any_order_and_only_their_own_node() {
        let mut f = folder();
        f.typed("/srv/ahjo/");
        let wants = f.wants();
        assert!(wants.contains(&Want::Folders {
            node: "rig".into(),
            dir: "/srv/ahjo/".into()
        }));
        assert!(f.wants().is_empty(), "each asked once");
        assert_eq!(f.shown().note, "Reading…");
        // An answer for another node, and one for a folder typed earlier,
        // arrive late: neither lists here.
        f.listed_by("other", "/srv/ahjo/", Ok(vec!["wrong".into()]));
        f.listed_by("rig", "/srv/", Ok(vec!["ahjo".into()]));
        assert!(f.shown().rows.is_empty());
        f.listed_by("rig", "/srv/ahjo/", Ok(vec!["engine".into()]));
        assert_eq!(f.shown().rows[0].path, "/srv/ahjo/engine");
        f.listed_by("rig", "/srv/x/", Err("no such folder".into()));
        f.typed("/srv/x/");
        assert_eq!(f.shown().note, "no such folder");
        // Another node forgets what was read.
        f.serve("rig2", "", vec![], None);
        f.typed("/srv/ahjo/");
        assert!(f.shown().rows.is_empty());
    }

    #[test]
    fn a_node_that_cannot_say_its_projects_keeps_the_last_and_says_why() {
        let mut f = folder();
        let project = ProjectSummary {
            path: "/srv/paja".into(),
            name: "Paja".into(),
            status: None,
            about: None,
            prefix: None,
            git: true,
            unreadable: None,
        };
        assert!(f.wants().contains(&Want::Projects { node: "rig".into() }));
        f.projects_of("rig", Ok(vec![project]));
        f.focused();
        assert!(f.wants().contains(&Want::Projects { node: "rig".into() }));
        f.projects_of("rig", Err("walk failed".into()));
        f.typed("paj");
        let shown = f.shown();
        assert_eq!(shown.rows[0].path, "/srv/paja");
        assert_eq!(
            shown.failed.as_deref(),
            Some("Projects unavailable: walk failed")
        );
        assert_eq!(f.projects(), ["/srv/paja"]);
    }

    /// A node switched to is asked at once, and the last node's late answer
    /// never stands for it.
    #[test]
    fn projects_follow_the_node_served_whatever_answers_late() {
        let summary = |path: &str| ProjectSummary {
            path: path.into(),
            name: String::new(),
            status: None,
            about: None,
            prefix: None,
            git: false,
            unreadable: None,
        };
        let mut f = folder();
        assert_eq!(f.wants(), [Want::Projects { node: "rig".into() }]);
        f.serve("win", "", vec![], None);
        assert_eq!(f.wants(), [Want::Projects { node: "win".into() }]);
        f.projects_of("win", Ok(vec![summary("C:/work/api")]));
        f.projects_of("rig", Ok(vec![summary("/srv/ahjo")]));
        assert_eq!(f.projects(), ["C:/work/api"]);
        // Back to the first node before the second answers: it is asked
        // again, the second's late answer stands for nothing, and only the
        // first's names its projects.
        f.serve("rig", "", vec![], None);
        assert_eq!(f.projects(), Vec::<&str>::new());
        f.serve("win", "", vec![], None);
        f.wants();
        f.serve("rig", "", vec![], None);
        assert_eq!(f.wants(), [Want::Projects { node: "rig".into() }]);
        f.projects_of("win", Ok(vec![summary("C:/late")]));
        assert_eq!(f.projects(), Vec::<&str>::new());
        f.projects_of("rig", Ok(vec![summary("/srv/ahjo")]));
        assert_eq!(f.projects(), ["/srv/ahjo"]);
    }
}
