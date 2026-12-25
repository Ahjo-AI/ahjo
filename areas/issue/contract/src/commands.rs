//! Typed issue commands shared by the node and clients.
use crate::{Item, Line, Listed, Relation, TextPart};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// List issues in configured projects, a page at a time: open ones unless
/// status or all says otherwise, each a short line (issue_show gives one's
/// text and family). Every project is named with its total; follow
/// next_cursor for the rest.
#[derive(Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListIssues {
    /// Include closed and merged items.
    #[serde(default)]
    pub all: bool,
    /// Only this project: its name as the list shows it, or the last part of
    /// that name (ahjo for ~/code/ahjo).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Only items with this status (open, in_progress, blocked, deferred,
    /// closed, or GitHub's draft and merged), closed ones too when named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// Only items assigned to this name; "" for unassigned ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    /// At most this many items, 1 to 500; 100 when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// The next_cursor of the page before, given back as it came, with the
    /// same filters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct IssuesListed {
    pub node: String,
    /// Every project the filters leave, each with this page's items and its
    /// total; items run in id order within a project, so a page boundary
    /// survives edits: an item created behind the cursor shows in no later
    /// page, and none is shown twice.
    pub projects: Vec<Listed>,
    /// Projects that changed and are still being read: told as they were
    /// before the change. Ask again in a few seconds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub none: Option<String>,
    /// Where the next page starts; absent on the last page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}
/// Search issues by words in their text and metadata, closed ones too, a
/// page at a time. Every item holding all the words matches, in project then
/// id order, not by relevance: read the titles to pick the one meant.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchIssues {
    pub query: String,
    /// At most this many, 1 to 500: 100, for a chat 20.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// The next_cursor of the page before, with the same query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// In full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full: Option<bool>,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct IssueMatch {
    pub project: String,
    #[serde(flatten)]
    pub item: Line,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct IssuesFound {
    pub node: String,
    /// This page's matches, by project and then id.
    pub items: Vec<IssueMatch>,
    /// Projects that changed and are still being read: told as they were
    /// before the change. Ask again in a few seconds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier: Vec<String>,
    /// How many items match in all.
    #[serde(default)]
    pub total: usize,
    /// Where the next page starts; absent on the last page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// What this summary leaves out, and what gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortened: Option<String>,
}
/// Show an issue and its family.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShowIssue {
    #[serde(rename = "ref")]
    pub reference: String,
    /// In full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full: Option<bool>,
    /// Family and comments, each.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct IssueShown {
    pub node: String,
    pub item: Item,
    pub line: String,
    pub family: Vec<Item>,
    /// A Bead's latest comments, oldest first and the newest last, at most
    /// 20 of them. A GitHub issue's are on its page (item.url).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<IssueComment>,
    /// How many earlier comments there are beyond those shown.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub earlier_comments: usize,
}
/// An issue with how it stands. Apart from [`IssueShown`], which every
/// command that changes an issue answers too, so that only this one's tool
/// carries the standing.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct IssueStands {
    #[serde(flatten)]
    pub shown: IssueShown,
    /// How a Bead stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<crate::Standing>,
}
/// What `issue_show` answers: all of it, or for a chat a summary.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum IssueAnswer {
    Full(Box<IssueStands>),
    Summary(Box<IssueSummary>),
}
impl IssueAnswer {
    /// All of it, for a caller that is no chat and so is given that.
    pub fn whole(self) -> Result<IssueStands, ahjo_core::Error> {
        match self {
            IssueAnswer::Full(shown) => Ok(*shown),
            IssueAnswer::Summary(_) => Err(ahjo_core::Error::new(
                crate::BAD_REQUEST,
                "the node answered with a summary of the issue",
            )),
        }
    }
}
/// What a command that changes an issue answers: all of it, or for a chat a
/// summary.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum IssueChanged {
    Full(Box<IssueShown>),
    Summary(Box<IssueSummary>),
}
/// An issue in short. Its fields read as those of the whole answer do.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct IssueSummary {
    pub node: String,
    /// The fields that an issue_edit gave; they are below as they stand now.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edited: Vec<String>,
    pub item: ItemSummary,
    /// What was just linked to it, its parent, then what is not closed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub family: Vec<Relative>,
    /// A Bead's latest comments, the newest last, each cut short: with limit,
    /// or one just added.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<IssueComment>,
    /// How many earlier comments there are beyond those shown.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub earlier_comments: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<crate::Standing>,
    /// What this summary leaves out, and what gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortened: Option<String>,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ItemSummary {
    pub reference: String,
    pub id: String,
    pub title: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assignees: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    pub updated: String,
    /// Markdown, as in the whole answer; a long text in it is cut, with its
    /// size said where it was.
    pub body: String,
}
/// One of an issue's family, in a line.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct Relative {
    /// What issue_show takes.
    pub id: String,
    pub relation: Relation,
    /// Left out, as its status is, when this node does not read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}
fn is_zero(n: &usize) -> bool {
    *n == 0
}
/// The most comments issue_show answers with, the latest ones.
pub const SHOWN_COMMENTS: usize = 20;
/// One comment on a Bead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct IssueComment {
    pub author: String,
    /// When it was written, as the store gives it (RFC 3339).
    pub created: String,
    pub text: String,
}
/// File an issue in a configured project.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateIssue {
    /// The project: its name as the list shows it, or the last part of that
    /// name (ahjo for ~/code/ahjo).
    pub project: String,
    pub title: String,
    pub description: String,
    #[serde(rename = "type", default)]
    pub kind: IssueKind,
    /// What must hold for it to be done. A Bead's only, as notes and design
    /// are; a GitHub issue has the description alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance: Option<String>,
    /// Where it stands and what comes next, for who takes it up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// How it is to be built, where that is decided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub design: Option<String>,
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IssueKind {
    #[default]
    Bug,
    Task,
    Feature,
    Chore,
}
impl IssueKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Bug => "bug",
            Self::Task => "task",
            Self::Feature => "feature",
            Self::Chore => "chore",
        }
    }
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct IssueCreated {
    pub reference: String,
}

/// Keep a report of something seen on screen: the user's words, the pins
/// and the picture, whole and unchanged in a folder of its own on the node.
/// It lands in its project at once, where the project's lead reads it; a
/// report without a project is refused. For the app's screen capture: an
/// agent that found a bug uses issue_create.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileReport {
    /// What the user wrote: the first line is the title. May be empty.
    #[serde(default)]
    pub text: String,
    /// What each pin marks, one line each ("Pin 1: the spot at 120,200, on
    /// Work - Google Chrome (chrome.exe)").
    #[serde(default)]
    pub pins: Vec<String>,
    /// What the app knew when the report was made: page, panel, builds,
    /// the focused session's name. Never a conversation's text.
    #[serde(default)]
    pub evidence: String,
    /// The screenshot, a PNG file on this node (as a drop answers its path).
    #[serde(default)]
    pub picture: Option<String>,
    /// Pictures of what pins mark, PNG files on this node. A pin's line
    /// says which is its own: not every pin has one.
    #[serde(default)]
    pub crops: Vec<String>,
    /// The project to file it in, as issue_create takes it. Required.
    #[serde(default)]
    pub project: Option<String>,
    /// The type of issue it becomes; a bug when not given, as an app from
    /// before the choice sends it.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<IssueKind>,
}
/// A report as the node keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Report {
    /// Its folder's name: the time it was made, then a random id.
    pub id: String,
    /// When it was made (RFC 3339).
    pub at: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pins: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub evidence: String,
    /// Its folder on the node, holding report.json and the picture.
    pub folder: String,
    /// The screenshot's path on the node, when one came with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
    /// The pictures of what pins mark, as they came.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub crops: Vec<String>,
    /// The type of issue chosen for it, when one was.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<IssueKind>,
    /// The project it was filed in, once it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The issue it became there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
}
/// List the reports kept on the node: those no project has taken yet,
/// oldest first, or every report with `all`.
#[derive(Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListReports {
    #[serde(default)]
    pub all: bool,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ReportsListed {
    pub node: String,
    pub reports: Vec<Report>,
}
/// Put an unsorted report (one kept before every report needed a project)
/// into the project it belongs to, where it becomes
/// an issue that names the report's folder. The folder stays as it was.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SortReport {
    /// The report's id, as report_list shows it.
    pub id: String,
    /// The project, as issue_create takes it.
    pub project: String,
}

/// Change an existing issue: only the fields given change, the rest stay as
/// they are. A Bead through bd in its own store; a GitHub issue takes title,
/// description, labels, assignee and open or closed, and refuses the rest as
/// not_supported. Answers the item and its family as issue_show does.
#[derive(Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditIssue {
    /// The issue: a Bead id, or an issue as owner/name#number.
    #[serde(rename = "ref")]
    pub reference: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Replaces the whole description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Replaces the whole acceptance criteria; "" clears them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance: Option<String>,
    /// Replaces the whole notes, a handoff among them, so read them first;
    /// "" clears them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// Replaces the whole design; "" clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub design: Option<String>,
    /// open, in_progress, blocked, deferred, closed or a status the store
    /// configures. closed closes it (with reason); from closed, any other
    /// reopens it first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// 0 (highest) to 4.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<u8>,
    /// The issue's type as bd names it: one issue_create takes, epic,
    /// decision, or a type the store configures.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Who it is assigned to; "" unassigns it. To take a Bead yourself use issue_claim: it refuses one somebody else has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub add_labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remove_labels: Vec<String>,
    /// The Bead it belongs under, in the same store; "" removes its parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Why it closes; only with status closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// In full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full: Option<bool>,
}
/// Claim a Bead for yourself: assigns it and sets it in_progress, refused as
/// claimed when someone else holds it and not_claimable when it is closed.
/// Answers the item and its family as issue_show does.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClaimIssue {
    #[serde(rename = "ref")]
    pub reference: String,
    /// Who claims it, such as your session's name; when not given, the chat
    /// that asks, or the node's user as bd names them. Claiming again under the same name
    /// changes nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    /// In full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full: Option<bool>,
}
/// Give a Bead back: unassigns it, and sets it open again if it was
/// in_progress, whoever held it. Answers the item and its family as
/// issue_show does.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReleaseIssue {
    #[serde(rename = "ref")]
    pub reference: String,
    /// In full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full: Option<bool>,
}
/// Add a comment to a Bead, such as a progress note, leaving its
/// description as it is; a repeated call adds it again. Answers the item,
/// its family and its latest comments as issue_show does.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CommentIssue {
    /// The Bead: its id as issue_list shows it.
    #[serde(rename = "ref")]
    pub reference: String,
    /// The comment, Markdown, any length.
    pub text: String,
    /// Who writes it, such as your session's name; the node's user as bd
    /// names them when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// In full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full: Option<bool>,
}
/// Link two Beads in one store, read as "ref <type> to": supersedes and
/// duplicates also close the replaced item. Answers ref and its family as
/// issue_show does, the link in it.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LinkIssue {
    #[serde(rename = "ref")]
    pub reference: String,
    pub to: String,
    #[serde(rename = "type")]
    pub kind: IssueLinkKind,
    /// In full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full: Option<bool>,
}
/// Remove a link made as issue_link makes it, named the same way ("ref
/// <type> to"); refused as not_linked when there is none. An item a
/// supersedes or duplicates link closed stays closed. Answers ref and its
/// family as issue_show does.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UnlinkIssue {
    #[serde(rename = "ref")]
    pub reference: String,
    pub to: String,
    #[serde(rename = "type")]
    pub kind: IssueLinkKind,
    /// In full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full: Option<bool>,
}
/// How ref stands to `to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IssueLinkKind {
    /// ref blocks to: to cannot finish before ref.
    Blocks,
    /// to is ref's parent; an item has one parent, so this replaces any other.
    Parent,
    /// See also, both ways.
    Related,
    /// ref replaces to, which bd closes as superseded.
    Supersedes,
    /// ref repeats to, and bd closes ref as its duplicate.
    Duplicates,
    /// ref was found while working on to.
    DiscoveredFrom,
}
impl IssueLinkKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Blocks => "blocks",
            Self::Parent => "parent",
            Self::Related => "related",
            Self::Supersedes => "supersedes",
            Self::Duplicates => "duplicates",
            Self::DiscoveredFrom => "discovered_from",
        }
    }
}

/// Read one item's text from the last snapshot, falling back to its tracker.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadSnapshot {
    pub reference: String,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct SnapshotTextRead {
    pub text: String,
    /// The same text as the pieces it is made of, each as written, for an
    /// app that edits one; none for a pull request.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<WrittenPart>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WrittenPart {
    pub part: TextPart,
    pub text: String,
}
/// For the app's own fields: replaces one text while it still says `was`,
/// else writes nothing and answers what it says now.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WriteIssue {
    #[serde(rename = "ref")]
    pub reference: String,
    pub part: TextPart,
    pub text: String,
    /// What the text said when the edit started.
    pub was: String,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct IssueWritten {
    pub outcome: WriteOutcome,
    /// What the text says now.
    pub now: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WriteOutcome {
    /// It says what was sent, also when it already did.
    Written,
    /// Somebody else changed it since the edit started; nothing was written.
    Changed,
}
/// Every comment on one Bead, oldest first.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListComments {
    #[serde(rename = "ref")]
    pub reference: String,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct CommentsListed {
    pub comments: Vec<IssueComment>,
}
/// Search the last snapshot without refreshing it, including its private text.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchSnapshot {
    pub query: String,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct SnapshotMatches {
    pub references: Vec<String>,
}
/// Clear away the sessions started for an issue, or for one under it, once its work is over; the issue stays as it is. One that is in use stays, with why: it works, has another unfinished issue, gets a scheduled prompt, is a running relay's seat or runs a program of its own. If any of that cannot be read, none ends.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EndWork {
    #[serde(rename = "ref")]
    pub reference: String,
    /// Only say which would end and which would stay.
    #[serde(default)]
    pub check: bool,
    /// End none but these, each by its `session` in an earlier answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only: Option<Vec<String>>,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct WorkEnded {
    pub node: String,
    /// The issue, by its canonical reference.
    pub issue: String,
    /// Every session started for it or for an issue under it; empty when there is none.
    pub sessions: Vec<SessionEnd>,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct SessionEnd {
    pub session: String,
    pub name: String,
    /// The issue it was started for.
    pub issue: String,
    pub outcome: EndOutcome,
    /// Why it stays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EndOutcome {
    Ended,
    /// With check: it can end.
    WouldEnd,
    Stays,
}
ahjo_core::typed_commands! {
    names NAMES;
    ListIssues => "issue_list", IssuesListed, timeout Duration::from_secs(35);
    SearchIssues => "issue_search", IssuesFound, timeout Duration::from_secs(35);
    ShowIssue => "issue_show", IssueAnswer, timeout Duration::from_secs(95);
    CreateIssue => "issue_create", IssueCreated, timeout Duration::from_secs(95);
    FileReport => "report_create", Report, timeout Duration::from_secs(95);
    ListReports => "report_list", ReportsListed, timeout Duration::from_secs(30);
    SortReport => "report_move", Report, timeout Duration::from_secs(95);
    EditIssue => "issue_edit", IssueChanged, timeout Duration::from_secs(185);
    ClaimIssue => "issue_claim", IssueChanged, timeout Duration::from_secs(95);
    ReleaseIssue => "issue_release", IssueChanged, timeout Duration::from_secs(95);
    EndWork => "issue_end_work", WorkEnded, timeout Duration::from_secs(95);
    CommentIssue => "issue_comment", IssueChanged, timeout Duration::from_secs(95);
    LinkIssue => "issue_link", IssueChanged, timeout Duration::from_secs(95);
    UnlinkIssue => "issue_unlink", IssueChanged, timeout Duration::from_secs(95);
    ReadSnapshot => "issue_read_snapshot", SnapshotTextRead, timeout Duration::from_secs(30);
    WriteIssue => "issue_write", IssueWritten, timeout Duration::from_secs(95);
    ListComments => "issue_list_comments", CommentsListed, timeout Duration::from_secs(35);
    SearchSnapshot => "issue_search_snapshot", SnapshotMatches, timeout Duration::from_secs(30);
}
