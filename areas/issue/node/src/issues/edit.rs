//! Changing an item through its own tracker: a Bead's fields, owner and
//! links with `bd` in the item's store, a GitHub issue's with `gh issue`.
//! Each answers the item as read again after the change, and each refusal
//! carries a code of the contract's with the safe next step.

use ahjo_core::Error;
use ahjo_issue_contract::commands::{
    EditIssue, IssueComment, IssueLinkKind, IssueWritten, SHOWN_COMMENTS, WriteIssue, WriteOutcome,
};
use ahjo_issue_contract::issue_ref::IssueRef;
use ahjo_issue_contract::{
    BAD_REQUEST, CHANGE_MADE, CHANGE_UNKNOWN, CLAIMED, CYCLE, INVALID_REFERENCE, INVALID_VALUE,
    LINK_CONFLICT, NO_STORE, NOT_CLAIMABLE, NOT_FOUND, NOT_LINKED, NOT_SUPPORTED, OTHER_STORE,
    TRACKER_ERROR, TextPart,
};

use super::beads::{TRY_AGAIN, change_unknown};
use super::item::Item;
use super::poller::Issues;
use super::{MissingItem, NoStore};

/// What a GitHub issue takes instead of a Bead-only change.
const GITHUB_EDITS: &str = "issue_edit changes its assignee, labels and state";

/// A Bead placed in one of this node's stores.
struct Bead {
    reference: IssueRef,
    folder: String,
    id: String,
}

impl Issues {
    /// The canonical reference for `written`, refused as `invalid_reference`
    /// when it places nothing, or as the store's failure when a store's
    /// prefix could not be read to place it.
    pub async fn place(&self, written: &str) -> Result<IssueRef, Error> {
        self.resolve(written).await.map_err(|error| {
            if error.chain().any(|e| e.is::<NoStore>())
                || format!("{error}").starts_with("placing ")
            {
                refused(error)
            } else {
                Error::new(
                    INVALID_REFERENCE,
                    format!(
                        "{error:#}; give a Bead id as issue_list shows it, \
                         bead:<node>:<folder>#<id>, or owner/name#number"
                    ),
                )
            }
        })
    }

    /// The item `reference` names, read as `issue_show` reads it.
    pub async fn read(&self, reference: &IssueRef) -> Result<Item, Error> {
        if let IssueRef::Bead { node, folder, .. } = reference {
            if *node != self.0.node {
                return Err(Error::new(
                    INVALID_REFERENCE,
                    format!("{reference} is on node {node}; run this there with --node {node}"),
                ));
            }
            if !self.is_store(folder) {
                return Err(Error::new(
                    NO_STORE,
                    format!(
                        "{folder} is not a Beads project in this node's [issue] projects; \
                         issue_list names the ones there are"
                    ),
                ));
            }
        }
        self.item(reference).await.map_err(refused)
    }

    /// The item after a change to it was made.
    async fn changed(&self, reference: &IssueRef) -> Result<Item, Error> {
        self.read(reference)
            .await
            .map_err(|error| change_stands(&reference.to_string(), &error))
    }

    /// Changes the fields `edit` gives and leaves the rest as they are.
    pub async fn edit(&self, edit: &EditIssue) -> Result<Item, Error> {
        let given = edit.title.is_some()
            || edit.description.is_some()
            || edit.acceptance.is_some()
            || edit.notes.is_some()
            || edit.design.is_some()
            || edit.status.is_some()
            || edit.priority.is_some()
            || edit.kind.is_some()
            || edit.assignee.is_some()
            || !edit.add_labels.is_empty()
            || !edit.remove_labels.is_empty()
            || edit.parent.is_some();
        if !given {
            return Err(Error::new(
                BAD_REQUEST,
                "nothing to change: give at least one field to edit",
            ));
        }
        if edit.reason.is_some() && edit.status.as_deref() != Some("closed") {
            return Err(Error::new(
                BAD_REQUEST,
                "reason is why an issue closes; give it with status closed",
            ));
        }
        if let Some(priority) = edit.priority.filter(|p| *p > 4) {
            return Err(Error::new(
                INVALID_VALUE,
                format!("priority {priority} is not one; give 0 (highest) to 4"),
            ));
        }
        let reference = self.place(&edit.reference).await?;
        if matches!(reference, IssueRef::Issue { .. }) {
            github_takes(edit)?;
        }
        let current = self.read(&reference).await?;
        // Somebody closed it first: these words would be kept nowhere. A
        // retry finds its own, but GitHub keeps them as a comment.
        if let Some(reason) = &edit.reason
            && current.status == "closed"
            && !is_same_text(current.written(TextPart::Reason), reason)
        {
            let next = match reference {
                IssueRef::Bead { .. } => {
                    "with another reason, so nothing was changed; add this one as a comment, \
                     and give any other field without it"
                }
                IssueRef::Issue { .. } => {
                    "so nothing was changed; look for this reason in its comments and add it if \
                     it is not there, and give any other field without it"
                }
            };
            return Err(Error::new(
                INVALID_VALUE,
                format!("{} is already closed, {next}", current.id),
            ));
        }
        match &reference {
            IssueRef::Bead { folder, id, .. } => self.edit_bead(folder, id, &current, edit).await?,
            IssueRef::Issue {
                owner,
                repo,
                number,
            } => {
                self.edit_github(&format!("{owner}/{repo}"), *number, &current, edit)
                    .await?
            }
        }
        self.refresh();
        self.changed(&reference).await
    }

    /// Replaces one text while it still says what the edit started from.
    /// Neither tracker has a compare-and-set, so a change made between this
    /// read and this write is still lost.
    pub async fn write(&self, asked: &WriteIssue) -> Result<IssueWritten, Error> {
        let text = asked.text.trim();
        let new = || Some(text.to_owned());
        let mut edit = EditIssue::default();
        match asked.part {
            TextPart::Title if text.is_empty() || text.contains('\n') => {
                return Err(Error::new(BAD_REQUEST, "a title is one line, not empty"));
            }
            TextPart::Title => edit.title = new(),
            TextPart::Description => edit.description = new(),
            TextPart::Design => edit.design = new(),
            TextPart::Acceptance => edit.acceptance = new(),
            TextPart::Notes => edit.notes = new(),
            TextPart::Reason => {
                return Err(Error::new(
                    NOT_SUPPORTED,
                    "why it closed is written by closing it",
                ));
            }
        }
        let reference = self.place(&asked.reference).await?;
        if matches!(reference, IssueRef::Issue { .. }) {
            github_takes(&edit)?;
        }
        let current = self.read(&reference).await?;
        let now = current.written(asked.part);
        let answer = |outcome, now: &str| {
            Ok(IssueWritten {
                outcome,
                now: now.to_owned(),
            })
        };
        // A retry of a write that did arrive finds its own text.
        if is_same_text(now, text) {
            return answer(WriteOutcome::Written, now);
        }
        if !is_same_text(now, &asked.was) {
            return answer(WriteOutcome::Changed, now);
        }
        match &reference {
            IssueRef::Bead { folder, id, .. } => {
                self.edit_bead(folder, id, &current, &edit).await?
            }
            IssueRef::Issue {
                owner,
                repo,
                number,
            } => {
                self.edit_github(&format!("{owner}/{repo}"), *number, &current, &edit)
                    .await?
            }
        }
        self.refresh();
        answer(WriteOutcome::Written, text)
    }

    async fn edit_bead(
        &self,
        folder: &str,
        id: &str,
        current: &Item,
        edit: &EditIssue,
    ) -> Result<(), Error> {
        let mut update = vec!["update".to_owned(), id.to_owned()];
        let mut set = |flag: &str, value: &str| update.push(format!("--{flag}={value}"));
        if let Some(title) = &edit.title {
            set("title", title);
        }
        if let Some(description) = &edit.description {
            set("description", description);
        }
        if let Some(acceptance) = &edit.acceptance {
            set("acceptance", acceptance);
        }
        if let Some(notes) = &edit.notes {
            set("notes", notes);
        }
        if let Some(design) = &edit.design {
            set("design", design);
        }
        if let Some(priority) = edit.priority {
            set("priority", &priority.to_string());
        }
        if let Some(kind) = &edit.kind {
            set("type", kind);
        }
        if let Some(assignee) = &edit.assignee {
            set("assignee", assignee);
        }
        for label in &edit.add_labels {
            set("add-label", label);
        }
        for label in &edit.remove_labels {
            set("remove-label", label);
        }
        if let Some(parent) = edit.parent.as_deref() {
            let parent = match parent {
                "" => String::new(),
                written => self.same_store(folder, id, written, "a parent").await?,
            };
            set("parent", &parent);
        }
        let was_closed = current.status == "closed";
        let (reopen, close) = match edit.status.as_deref() {
            Some("closed") => (false, !was_closed),
            Some(status) => {
                // bd's reopen leaves it open; another status is set after.
                if !(was_closed && status == "open") {
                    set("status", status);
                }
                (was_closed, false)
            }
            None => (false, false),
        };
        let mut done: Vec<&str> = Vec::new();
        let bd = &self.0.bd;
        let after = |done: &[&str], error: anyhow::Error| match done {
            [] => refused(error),
            done => {
                let error = refused(error);
                Error::new(
                    error.code.clone(),
                    format!("{id} was {}; then: {}", done.join(" and "), error.message),
                )
            }
        };
        if reopen {
            bd.write(folder, &["reopen".into(), id.into()])
                .await
                .map_err(|e| after(&done, e))?;
            done.push("reopened");
        }
        if update.len() > 2 {
            bd.write(folder, &update)
                .await
                .map_err(|e| after(&done, e))?;
            done.push("updated");
        }
        if close {
            let mut args = vec!["close".to_owned(), id.to_owned()];
            if let Some(reason) = &edit.reason {
                args.push(format!("--reason={reason}"));
            }
            bd.write(folder, &args).await.map_err(|e| after(&done, e))?;
        }
        Ok(())
    }

    async fn edit_github(
        &self,
        repo: &str,
        number: u64,
        current: &Item,
        edit: &EditIssue,
    ) -> Result<(), Error> {
        let mut args = vec!["edit".to_owned(), number.to_string()];
        let mut set = |flag: &str, value: &str| {
            args.push(format!("--{flag}"));
            args.push(value.to_owned());
        };
        if let Some(title) = &edit.title {
            set("title", title);
        }
        if let Some(description) = &edit.description {
            set("body", description);
        }
        for label in &edit.add_labels {
            set("add-label", label);
        }
        for label in &edit.remove_labels {
            set("remove-label", label);
        }
        if let Some(assignee) = &edit.assignee {
            for other in current.assignees.iter().filter(|a| *a != assignee) {
                set("remove-assignee", other);
            }
            if !assignee.is_empty() && !current.assignees.contains(assignee) {
                set("add-assignee", assignee);
            }
        }
        let gh = &self.0.gh;
        if args.len() > 2 {
            gh.issue(repo, &args).await.map_err(refused)?;
        }
        let state = match edit.status.as_deref() {
            Some("closed") if current.status != "closed" => {
                let mut close = vec!["close".to_owned(), number.to_string()];
                if let Some(reason) = &edit.reason {
                    close.extend(["--comment".to_owned(), reason.clone()]);
                }
                Some(close)
            }
            Some("open") if current.status == "closed" => {
                Some(vec!["reopen".to_owned(), number.to_string()])
            }
            _ => None,
        };
        if let Some(state) = state {
            gh.issue(repo, &state).await.map_err(refused)?;
        }
        Ok(())
    }

    /// Claims a Bead for `assignee`, or for who asks: a chat, or the node's
    /// user as bd names them.
    pub async fn claim(&self, written: &str, assignee: Option<&str>) -> Result<Item, Error> {
        let bead = self.bead(written, "claimed", GITHUB_EDITS).await?;
        if assignee == Some("") {
            return Err(Error::new(
                BAD_REQUEST,
                "assignee is who claims it; leave it out to claim as the node's user",
            ));
        }
        self.0
            .bd
            .claim(&bead.folder, &bead.id, assignee)
            .await
            .map_err(refused)?;
        self.refresh();
        self.changed(&bead.reference).await
    }

    /// Unassigns a Bead, and opens it again if it was in progress.
    pub async fn release(&self, written: &str) -> Result<Item, Error> {
        let bead = self.bead(written, "released", GITHUB_EDITS).await?;
        let current = self.read(&bead.reference).await?;
        let mut args = vec![
            "update".to_owned(),
            bead.id.clone(),
            "--assignee=".to_owned(),
        ];
        if current.status == "in_progress" {
            args.push("--status=open".into());
        }
        self.0
            .bd
            .write(&bead.folder, &args)
            .await
            .map_err(refused)?;
        self.refresh();
        self.changed(&bead.reference).await
    }

    /// Adds a comment to a Bead, by `author` or by the node's user as bd
    /// names them.
    pub async fn comment(
        &self,
        written: &str,
        text: &str,
        author: Option<&str>,
    ) -> Result<Item, Error> {
        if text.trim().is_empty() {
            return Err(Error::new(
                BAD_REQUEST,
                "text is empty; give the comment's words",
            ));
        }
        let bead = self
            .bead(
                written,
                "commented on",
                "comment on it on its page, or with gh issue comment",
            )
            .await?;
        let mut args = vec!["comments".to_owned(), "add".to_owned(), bead.id.clone()];
        match author {
            Some("") => {
                return Err(Error::new(
                    BAD_REQUEST,
                    "author is who writes it; leave it out to write as the node's user",
                ));
            }
            Some(name) => args.push(format!("--author={name}")),
            None => {}
        }
        // The text after "--", so one that starts with a dash is not a flag.
        args.extend(["--".to_owned(), text.to_owned()]);
        self.0
            .bd
            .write(&bead.folder, &args)
            .await
            .map_err(refused)?;
        // The list shows only how many there are, which the store's watcher
        // sends on.
        self.changed(&bead.reference).await
    }

    /// A Bead's latest comments, at most [`SHOWN_COMMENTS`] with the newest
    /// last, and how many earlier ones there are; none for a GitHub issue.
    pub async fn comments(&self, item: &Item) -> Result<(Vec<IssueComment>, usize), Error> {
        let mut all = self.all_comments(item).await?;
        let earlier = all.len().saturating_sub(SHOWN_COMMENTS);
        Ok((all.split_off(earlier), earlier))
    }

    /// Every comment on a Bead, the newest last; none for a GitHub issue.
    /// A Bead the store counts none on is not asked about.
    pub async fn all_comments(&self, item: &Item) -> Result<Vec<IssueComment>, Error> {
        if item.comment_count == 0 && !item.is_uncounted {
            return Ok(Vec::new());
        }
        let Ok(IssueRef::Bead { folder, id, .. }) =
            ahjo_issue_contract::issue_ref::parse_resolved(&item.reference)
        else {
            return Ok(Vec::new());
        };
        let all = self.0.bd.comments(&folder, &id).await.map_err(refused)?;
        let comment = |c: super::beads::Comment| IssueComment {
            author: c.author,
            created: c.created_at,
            text: c.text,
        };
        Ok(all.into_iter().map(comment).collect())
    }

    /// Links `written` to `to` as `kind` says, read "ref <kind> to".
    pub async fn link(&self, written: &str, to: &str, kind: IssueLinkKind) -> Result<Item, Error> {
        let bead = self.bead(written, "linked", GITHUB_EDITS).await?;
        let to = self
            .same_store(&bead.folder, &bead.id, to, "a link")
            .await?;
        let id = bead.id.clone();
        let args: Vec<String> = match kind {
            IssueLinkKind::Blocks => vec!["dep".into(), "add".into(), to, id],
            IssueLinkKind::Parent => vec!["update".into(), id, format!("--parent={to}")],
            IssueLinkKind::Related => vec!["dep".into(), "relate".into(), id, to],
            IssueLinkKind::Supersedes => vec!["supersede".into(), to, format!("--with={id}")],
            IssueLinkKind::Duplicates => vec!["duplicate".into(), id, format!("--of={to}")],
            IssueLinkKind::DiscoveredFrom => vec![
                "dep".into(),
                "add".into(),
                id,
                to,
                "--type=discovered-from".into(),
            ],
        };
        self.0
            .bd
            .write(&bead.folder, &args)
            .await
            .map_err(refused)?;
        self.refresh();
        self.changed(&bead.reference).await
    }

    /// Removes the link `link` would have made, refused when it is not there.
    pub async fn unlink(
        &self,
        written: &str,
        to: &str,
        kind: IssueLinkKind,
    ) -> Result<Item, Error> {
        let bead = self.bead(written, "unlinked", GITHUB_EDITS).await?;
        let to = self
            .same_store(&bead.folder, &bead.id, to, "a link")
            .await?;
        let id = bead.id.as_str();
        // Each kind as bd keeps it: the Bead it starts at, the one it names,
        // and the types bd gives it.
        let (from, onto, types): (&str, &str, &[&str]) = match kind {
            IssueLinkKind::Blocks => (&to, id, &["blocks"]),
            IssueLinkKind::Parent => (id, &to, &["parent-child"]),
            IssueLinkKind::Related => (id, &to, &["relates-to", "related"]),
            IssueLinkKind::Supersedes => (&to, id, &["supersedes"]),
            IssueLinkKind::Duplicates => (id, &to, &["duplicates"]),
            IssueLinkKind::DiscoveredFrom => (id, &to, &["discovered-from"]),
        };
        let links = self
            .0
            .bd
            .links(&bead.folder, id, &to)
            .await
            .map_err(refused)?;
        let found = |from: &str, onto: &str| {
            links.iter().any(|link| {
                link.issue_id == from
                    && link.depends_on_id == onto
                    && types.contains(&link.kind.as_str())
            })
        };
        // A related link may be kept at either end, or at both.
        let mut ends = Vec::new();
        if found(from, onto) {
            ends.push((from, onto));
        }
        if kind == IssueLinkKind::Related && found(onto, from) {
            ends.push((onto, from));
        }
        if ends.is_empty() {
            return Err(Error::new(
                NOT_LINKED,
                format!(
                    "{id} has no {} link to {to}; issue_show {id} lists its links",
                    kind.as_str()
                ),
            ));
        }
        for (from, onto) in ends {
            let args = if kind == IssueLinkKind::Parent {
                vec!["update".into(), from.into(), "--parent=".into()]
            } else {
                vec!["dep".into(), "remove".into(), from.into(), onto.into()]
            };
            self.0
                .bd
                .write(&bead.folder, &args)
                .await
                .map_err(refused)?;
        }
        self.refresh();
        self.changed(&bead.reference).await
    }

    /// The Bead `written` names, which must exist; a GitHub issue is refused
    /// as not_supported, saying it cannot be `done` here and what to do
    /// `next`.
    async fn bead(&self, written: &str, done: &str, next: &str) -> Result<Bead, Error> {
        let reference = self.place(written).await?;
        let IssueRef::Bead { folder, id, .. } = &reference else {
            return Err(Error::new(
                NOT_SUPPORTED,
                format!("{reference} is a GitHub issue, which Ahjo has not {done}; {next}"),
            ));
        };
        self.read(&reference).await?;
        Ok(Bead {
            folder: folder.clone(),
            id: id.clone(),
            reference,
        })
    }

    /// The id of the Bead `written` names, which must be another Bead in
    /// `folder`'s store: bd links only within one store.
    async fn same_store(
        &self,
        folder: &str,
        id: &str,
        written: &str,
        what: &str,
    ) -> Result<String, Error> {
        let reference = self.place(written).await?;
        match &reference {
            IssueRef::Bead {
                folder: other,
                id: other_id,
                node,
            } if *other == folder && *node == self.0.node => {
                if other_id == id {
                    return Err(Error::new(
                        BAD_REQUEST,
                        format!("{id} cannot be linked to itself; name another Bead"),
                    ));
                }
                self.read(&reference).await?;
                Ok(other_id.clone())
            }
            _ => Err(Error::new(
                OTHER_STORE,
                format!(
                    "{reference} is not in {folder}'s store, and bd keeps {what} only \
                     between Beads of one store; name the link in each item's text instead"
                ),
            )),
        }
    }
}

/// Whether two texts say the same: a tracker may keep another line ending,
/// and the space around a text is not shown.
fn is_same_text(a: &str, b: &str) -> bool {
    a.trim().lines().eq(b.trim().lines())
}

/// Refuses, by name, the first field `edit` gives that a GitHub issue does
/// not have.
fn github_takes(edit: &EditIssue) -> Result<(), Error> {
    github_lacks(&[
        ("acceptance", edit.acceptance.is_some()),
        ("notes", edit.notes.is_some()),
        ("design", edit.design.is_some()),
        ("priority", edit.priority.is_some()),
        ("type", edit.kind.is_some()),
        ("parent", edit.parent.is_some()),
        (
            "status",
            edit.status
                .as_deref()
                .is_some_and(|s| s != "open" && s != "closed"),
        ),
    ])
}

/// Refuses the first of `fields` that is given, each a field no GitHub issue
/// has and whether the caller gave it.
pub(crate) fn github_lacks(fields: &[(&str, bool)]) -> Result<(), Error> {
    if let Some((field, _)) = fields.iter().find(|(_, given)| *given) {
        return Err(Error::new(
            NOT_SUPPORTED,
            format!(
                "a GitHub issue has no {field} Ahjo can set (its text is the description, \
                 its status open or closed); leave {field} out"
            ),
        ));
    }
    Ok(())
}

/// The refusal when a change to `reference` was made but could not be read
/// back: it says that the change stands, so nobody makes it twice.
pub(crate) fn change_stands(reference: &str, error: &Error) -> Error {
    let why = error.message.trim_end_matches(TRY_AGAIN);
    Error::new(
        CHANGE_MADE,
        format!(
            "the change to {reference} was made, so do not repeat it; only reading it back \
             failed ({why}), and issue_show shows it in a minute"
        ),
    )
}

/// What a tracker's refusal means: the contract's code for it, with the
/// tracker's words and the safe next step.
pub(crate) fn refused(error: anyhow::Error) -> Error {
    let message = format!("{error:#}");
    let has = |words: &str| message.contains(words);
    let (code, next) = if error.chain().any(|e| e.is::<MissingItem>()) || has("no issue found") {
        // The message says which item and where; the app shows it as it is.
        (NOT_FOUND, "")
    } else if error.chain().any(|e| e.is::<NoStore>()) {
        (
            NO_STORE,
            "make the store with bd init in that folder, or remove the project from [issue] projects",
        )
    } else if change_unknown(&error) {
        // Its words say what to look at.
        (CHANGE_UNKNOWN, "")
    } else if has("would create a cycle") {
        (
            CYCLE,
            "issue_show both items to find the chain of blockers, and unlink the one that closes it",
        )
    } else if has("already claimed by") {
        (
            CLAIMED,
            "leave it to its holder, or reassign it on purpose with issue_edit assignee",
        )
    } else if has("not claimable") {
        (NOT_CLAIMABLE, "reopen it first with issue_edit status open")
    } else if has("invalid status")
        || has("invalid priority")
        || has("invalid issue type")
        || has("can only block")
    {
        (
            INVALID_VALUE,
            "give a value the store takes; issue_list shows the ones in use",
        )
    } else if has("already exists with type") {
        (
            LINK_CONFLICT,
            "issue_unlink the link there is first, then link them again",
        )
    } else {
        (TRACKER_ERROR, "")
    };
    match next {
        "" => Error::new(code, message),
        next => Error::new(code, format!("{message}; {next}")),
    }
}
