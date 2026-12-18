//! The few requests that cross pages, as plain data, so no page depends on
//! another: a page asks through its Host, and the page that answers that
//! ask gets it. A page declares what it answers in [`crate::Page::ANSWERS`].

use ahjo_core::NodeId;

/// The issue a session is started for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchIssue {
    pub reference: String,
    /// What the session is named for.
    pub title: String,
}

/// Something a page wants done where another page does it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Hand a reference to a session, as Send to Session does: the one
    /// `target` names, or with none named the one the answering page has
    /// in focus. A named session that has gone is not replaced: Send asks
    /// for a target (`first_target` in the terminals' Send says why).
    Send {
        reference: String,
        target: Option<SessionTarget>,
    },
    /// Open a path on a node in the file viewer: as its own page, or
    /// `beside` the page that asked, in the panel.
    OpenPath {
        node: NodeId,
        path: String,
        beside: bool,
    },
    /// Show a thing where it lives: `what` names its kind (a path, an item,
    /// a run, a document), `id` which one, on `node` if one is named, at
    /// `part` of it if one is (a run's step, a file's line); `beside` the
    /// page that asked (a session: in Peek over it), or as the answering
    /// page.
    Reveal {
        what: String,
        id: String,
        node: Option<NodeId>,
        part: Option<String>,
        beside: bool,
    },
    /// Start a session on `node` in the `folder` checked out there, named
    /// `name` or the next free name after it. The answering page launches
    /// it with its own harness and settings and says how it went; asked
    /// from another page, it shows the session over that page.
    Launch {
        node: NodeId,
        folder: String,
        /// The issue it is started for.
        issue: Option<LaunchIssue>,
    },
    /// Report something the asking page shows, with the report flow of the
    /// page that answers it (the pin layer over the frozen screen, filed in
    /// a project's store, ADR 0008): `about` is what it is about, in words
    /// that go with the report, and `project` the project it most likely
    /// belongs to, by a name its window would show (`landmass-host`), on
    /// `node` when the thing is one node's, for the flow to choose when it
    /// is one it files in. `about` never holds a private workspace's lines.
    Report {
        about: String,
        project: Option<String>,
        node: Option<NodeId>,
    },
}

/// A terminal session, wherever it runs: its node, whose tmux server (the
/// Unix user, empty for the node's own) and its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionTarget {
    pub node: NodeId,
    pub user: String,
    pub name: String,
}

/// An ask a page answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answers {
    Send,
    OpenPath,
    Launch,
    Report,
    /// Reveals of this kind of thing.
    Reveal(&'static str),
}

impl Ask {
    /// Whether a page that answers `a` answers this.
    pub fn answered_by(&self, a: &Answers) -> bool {
        match (self, a) {
            (Ask::Send { .. }, Answers::Send)
            | (Ask::OpenPath { .. }, Answers::OpenPath)
            | (Ask::Launch { .. }, Answers::Launch)
            | (Ask::Report { .. }, Answers::Report) => true,
            (Ask::Reveal { what, .. }, Answers::Reveal(w)) => what == w,
            _ => false,
        }
    }

    /// Whether it is answered beside the page that asked, leaving that
    /// page shown: in the panel ([`crate::Host::show_panel`]) or over the
    /// page (a session in Peek). Send always is: one writes to a session
    /// while reading what one sends. So is Launch: the page that asked
    /// stays shown, so the user stays at their work. So is Report: the
    /// report stands on what the page that asked shows.
    pub fn beside(&self) -> bool {
        matches!(
            self,
            Ask::Send { .. }
                | Ask::Launch { .. }
                | Ask::Report { .. }
                | Ask::OpenPath { beside: true, .. }
                | Ask::Reveal { beside: true, .. }
        )
    }

    /// What it asks, in words for the status line.
    pub fn describe(&self) -> String {
        match self {
            Ask::Send { .. } => "send to a session".into(),
            Ask::OpenPath { path, .. } => format!("open {path}"),
            Ask::Reveal { what, id, .. } => format!("show the {what} {id}"),
            Ask::Launch { folder, .. } => format!("start a session in {folder}"),
            Ask::Report { .. } => "file a report".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ask_goes_to_what_answers_its_kind() {
        let send = Ask::Send {
            reference: "x".into(),
            target: None,
        };
        let run = Ask::Reveal {
            what: "run".into(),
            id: "r1".into(),
            node: None,
            part: None,
            beside: false,
        };
        assert!(send.answered_by(&Answers::Send));
        assert!(!send.answered_by(&Answers::OpenPath));
        assert!(run.answered_by(&Answers::Reveal("run")));
        assert!(!run.answered_by(&Answers::Reveal("item")));
        assert_eq!(run.describe(), "show the run r1");
        let launch = Ask::Launch {
            node: NodeId("n".into()),
            folder: "/srv/x".into(),
            issue: None,
        };
        assert!(launch.answered_by(&Answers::Launch));
        assert!(!launch.answered_by(&Answers::Send));
        assert!(!send.answered_by(&Answers::Launch));
        assert_eq!(launch.describe(), "start a session in /srv/x");
    }

    #[test]
    fn a_report_is_answered_by_what_files_reports_beside_the_asker() {
        let report = Ask::Report {
            about: "web failed".into(),
            project: Some("landmass-host".into()),
            node: Some(NodeId("n".into())),
        };
        assert!(report.answered_by(&Answers::Report));
        assert!(!report.answered_by(&Answers::Send));
        assert!(report.beside(), "the report stands on what the asker shows");
        assert_eq!(report.describe(), "file a report");
    }

    #[test]
    fn a_launch_is_answered_beside_the_page_that_asked() {
        let launch = Ask::Launch {
            node: NodeId("n".into()),
            folder: "/srv/x".into(),
            issue: None,
        };
        assert!(launch.beside());
    }

    #[test]
    fn a_reveal_marked_beside_is_answered_beside_the_asker() {
        let reveal = |beside| Ask::Reveal {
            what: "item".into(),
            id: "ahjo-1".into(),
            node: None,
            part: None,
            beside,
        };
        assert!(reveal(true).beside());
        assert!(!reveal(false).beside());
        let send = Ask::Send {
            reference: "x".into(),
            target: None,
        };
        assert!(send.beside(), "Send opens beside whatever asks it");
    }
}
