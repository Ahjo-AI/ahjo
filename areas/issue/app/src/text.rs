//! Items' text, which the snapshot leaves out: read from the item's node
//! when the item shows, and searched on the nodes when the search changes.
use crate::Issue;
use ahjo_core::NodeId;
use ahjo_issue_contract::commands::{
    IssueComment, ListComments, ReadSnapshot, SearchSnapshot, WrittenPart,
};
use gpui::Context;
use std::collections::HashSet;
use std::time::Duration;

/// How long an item is in hand before its comments are read, which runs the
/// tracker: the keys walk past many.
const SETTLES: Duration = Duration::from_millis(200);

/// One item's text as the page has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Text {
    /// Being read; what was read for an older update meanwhile.
    Reading(Option<(String, Vec<WrittenPart>)>),
    /// Whole, and as the pieces it is made of; none from a node that does
    /// not send them.
    Read(String, Vec<WrittenPart>),
    Failed(String),
}

/// Held in place of a count for comments that are to be read again.
const STALE: u32 = u32::MAX;

/// A Bead's comments as the page has them, oldest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Comments {
    /// Being read, by the read of this number; those read before meanwhile.
    Reading(Vec<IssueComment>, u64),
    Read(Vec<IssueComment>),
    Failed(Vec<IssueComment>, String),
}
impl Comments {
    fn held(&self) -> &Vec<IssueComment> {
        match self {
            Self::Reading(held, _) | Self::Read(held) | Self::Failed(held, _) => held,
        }
    }
}

impl Issue {
    /// The text of `row`, read from its node if the board left it out and
    /// it was not yet read for the row's latest update.
    pub(crate) fn want_text(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(r) = self.board.rows.get(row) else {
            return;
        };
        let older = match self.texts.get(&r.reference) {
            Some((updated, _)) if *updated == r.updated => return,
            Some((_, Text::Read(text, parts))) => Some((text.clone(), parts.clone())),
            Some((_, Text::Reading(Some(older)))) => Some(older.clone()),
            _ => None,
        };
        let Some(node) = self.node_for_project(r.project) else {
            return;
        };
        let (reference, updated) = (r.reference.clone(), r.updated);
        self.texts
            .insert(reference.clone(), (updated, Text::Reading(older)));
        let task = self.host.call(
            NodeId(node),
            ReadSnapshot {
                reference: reference.clone(),
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let text = match task.await {
                Ok(answer) => Text::Read(answer.text, answer.parts),
                Err(error) => Text::Failed(error.message),
            };
            let _ = this.update(cx, |w, cx| {
                // A read for an update since replaced is dropped.
                if w.texts.get(&reference).map(|(u, _)| *u) == Some(updated) {
                    if let Text::Read(_, parts) = &text {
                        let read = |part| {
                            parts
                                .iter()
                                .find(|p| p.part == part)
                                .map_or_else(String::new, |p| p.text.clone())
                        };
                        w.drafts.update(cx, |d, _| d.text_read(&reference, read));
                    }
                    w.texts.insert(reference, (updated, text));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The items the nodes say hold `query`'s words in their text, as far
    /// as they have answered.
    pub(crate) fn hits_for(&self, query: &str) -> &HashSet<String> {
        static NONE: std::sync::LazyLock<HashSet<String>> = std::sync::LazyLock::new(HashSet::new);
        if self.text_hits.0 == query.trim() {
            &self.text_hits.1
        } else {
            &NONE
        }
    }

    /// The text of `row` as far as the page has it.
    pub(crate) fn text_of(&self, row: usize) -> Text {
        let r = &self.board.rows[row];
        match self.texts.get(&r.reference) {
            Some((_, text @ (Text::Read(..) | Text::Reading(Some(_))))) => text.clone(),
            // An item read alone came with its text whole.
            _ if !r.body.is_empty() => Text::Read(r.body.clone(), Vec::new()),
            Some((_, text)) => text.clone(),
            None => Text::Reading(None),
        }
    }

    /// The comments of `row`, read from its node if it has any that were
    /// not yet read.
    pub(crate) fn want_comments(&mut self, row: usize, cx: &mut Context<Self>) {
        let r = &self.board.rows[row];
        let older = match self.comments.get(&r.reference) {
            Some((count, _)) if *count == r.comments => return,
            // One written here is shown before the board counts it.
            Some((count, Comments::Read(all)))
                if *count != STALE && all.len() == r.comments as usize =>
            {
                return;
            }
            Some((_, comments)) => comments.held().clone(),
            None if r.comments == 0 => return,
            None => Vec::new(),
        };
        let Some(node) = self
            .node_for_project(r.project)
            .filter(|_| self.is_bead(row))
        else {
            return;
        };
        let (reference, count) = (r.reference.clone(), r.comments);
        self.comment_reads += 1;
        let read = self.comment_reads;
        self.comments
            .insert(reference.clone(), (count, Comments::Reading(older, read)));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLES).await;
            let asked = this.update(cx, |w, cx| {
                if !w.is_in_hand(&reference) {
                    w.comments.remove(&reference);
                    return None;
                }
                let list = ListComments {
                    reference: reference.clone(),
                };
                Some(w.host.call(NodeId(node), list, cx))
            });
            let Ok(Some(asked)) = asked else {
                return;
            };
            let answer = asked.await;
            let _ = this.update(cx, |w, cx| {
                // A read since replaced, or a comment that arrived
                // meanwhile, stands instead.
                if let Some((read_for, comments)) = w.comments.get_mut(&reference)
                    && *read_for == count
                    && let Comments::Reading(older, by) = comments
                    && *by == read
                {
                    *comments = match answer {
                        Ok(answer) => Comments::Read(answer.comments),
                        Err(error) => Comments::Failed(std::mem::take(older), error.message),
                    };
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The comments of `row` as far as the page has them; none when it has
    /// none.
    pub(crate) fn comments_of(&self, row: usize) -> Option<&Comments> {
        self.comments
            .get(&self.board.rows[row].reference)
            .map(|(_, comments)| comments)
    }

    /// Something written on an item arrived, or may have.
    pub(crate) fn said(&mut self, said: &crate::drafts::Said, cx: &mut Context<Self>) {
        use crate::drafts::Said;
        match said {
            Said::Commented {
                reference,
                comments,
                earlier,
            } => {
                let count = self
                    .board
                    .find(reference)
                    .map_or(0, |row| self.board.rows[row].comments);
                let mut all = self
                    .comments
                    .get(reference)
                    .map(|(_, held)| held.held().clone())
                    .unwrap_or_default();
                // The ones before the latest were read, or are read now.
                if all.len() >= *earlier {
                    all.truncate(*earlier);
                    all.extend(comments.iter().cloned());
                    self.comments
                        .insert(reference.clone(), (count, Comments::Read(all)));
                } else {
                    self.comments.remove(reference);
                }
            }
            Said::Changed {
                reference,
                comments,
            } => {
                // Read again whatever the board counts: a busy store may
                // hold one it has not sent on.
                if *comments {
                    self.comments
                        .entry(reference.clone())
                        .or_insert_with(|| (STALE, Comments::Read(Vec::new())))
                        .0 = STALE;
                }
            }
        }
        cx.notify();
    }

    /// Asks every node which items' text holds `query`'s words, for the
    /// page's search or the panel's find; the list takes each answer in as
    /// it lands, if the words are still those. The same words asked again,
    /// for a new snapshot, keep what was found.
    pub(crate) fn search_text(&mut self, query: &str, cx: &mut Context<Self>) {
        let query = query.trim().to_string();
        if self.text_hits.0 != query {
            self.text_hits = (query.clone(), HashSet::new());
        }
        if ahjo_issue_contract::text::terms(&query).is_empty() {
            return;
        }
        for node in self.snapshots.keys() {
            let task = self.host.call(
                NodeId(node.clone()),
                SearchSnapshot {
                    query: query.clone(),
                },
                cx,
            );
            let query = query.clone();
            cx.spawn(async move |this, cx| {
                let answer = task.await;
                let _ = this.update(cx, |w, cx| {
                    let found = answer
                        .map(|answer| answer.references)
                        .map_err(|error| error.message);
                    if w.text_hits.0 != query {
                        return;
                    }
                    match found {
                        Ok(found) if found.is_empty() => {}
                        Ok(found) => {
                            w.text_hits.1.extend(found);
                            w.relist(cx);
                            cx.notify();
                        }
                        // The titles still match; the page says the text
                        // could not be searched.
                        Err(error) => {
                            w.host
                                .toast(&format!("Searching the text failed: {error}"), cx);
                        }
                    }
                });
            })
            .detach();
        }
    }
}
