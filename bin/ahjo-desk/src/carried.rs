//! An unsent answer whose round is over: a new round came, or the ask was
//! answered elsewhere or closed. What he wrote is never lost without a
//! word. With a new round his words and files go into his answer to it,
//! still his to send; picks and marks were on what the old round showed,
//! and stay behind, all but their words. When the ask is closed they are
//! his to copy, and are kept until he has done so or closed what says it.

use crate::answer::{Draft, DraftKey};
use crate::app::{DeskApp, Key};
use ahjo_app_kit::frame::Status;
use gpui::{ClipboardItem, Context};
use std::collections::BTreeSet;
use std::time::SystemTime;

/// What he is still to be told of his unsent answers.
#[derive(Default)]
pub(crate) struct Unsent {
    /// The asks whose new rounds took in what he had written.
    moved: BTreeSet<String>,
    /// The answers whose asks are closed.
    closed: BTreeSet<DraftKey>,
    /// What the status line tells him now, and when it was said.
    said: Option<(SystemTime, Said)>,
}

enum Said {
    Moved(BTreeSet<String>),
    Closed(Vec<DraftKey>),
}

impl DeskApp {
    /// Moves on the unsent answers of desk `d`, just read, whose rounds are
    /// over. One on its way, or waiting out its undo, stays until it is
    /// known how it went.
    pub(crate) fn carry_drafts(&mut self, d: usize, cx: &mut Context<Self>) {
        self.tell_refusals_over(d, cx);
        let url = self.desks[d].place.url.clone();
        self.unsent.closed.retain(|key| key.0 != url);
        let is_over = |key: &&DraftKey| {
            let ask = self.ask(&(d, key.1.clone()));
            // Nor into an answer that is on its way already, as it was.
            let next = ask.map(|a| (url.clone(), key.1.clone(), a.round()));
            key.0 == url
                && !ask.is_some_and(|a| a.round() == key.2 && a.is_open())
                && !self.is_on_its_way(key)
                && !next.is_some_and(|next| self.is_on_its_way(&next))
        };
        let mut over: Vec<DraftKey> = self.drafts.keys().filter(is_over).cloned().collect();
        over.sort();
        for old in over {
            let key: Key = (d, old.1.clone());
            let now = self.ask(&key).filter(|a| a.is_open()).map(|a| a.round());
            let words = written(&self.drafts[&old]);
            let is_empty = words.is_empty() && self.drafts[&old].attachments.is_empty();
            if now.is_none() && !is_empty {
                self.unsent.closed.insert(old);
                continue;
            }
            self.drafts_changed = true;
            if let Some(draft) = self.drafts.remove(&old)
                && let Some(round) = now
                && !is_empty
            {
                let next = (url.clone(), key.1.clone(), round);
                take_in(self.drafts.entry(next).or_default(), words, draft);
                self.unsent.moved.insert(key.1.clone());
            }
            // The field shows what stands in the answer in front.
            if self.current.as_ref() == Some(&key) {
                self.point_words(cx);
            }
        }
        self.tell_unsent(cx);
    }

    /// Says which new rounds took in what he had written, then which asks
    /// closed before he sent his answer, with his words to copy. Never over
    /// other words: runs as the status line changes, so it is said when that
    /// is free, and again if other words covered it.
    pub(crate) fn tell_unsent(&mut self, cx: &mut Context<Self>) {
        let shown = self.frame.read(cx).status_shown().map(|said| said.at);
        let said = self.unsent.said.take_if(|(at, _)| shown != Some(*at));
        match said {
            // It had its time, or he closed it.
            Some((_, Said::Moved(ids))) if shown.is_none() => {
                self.unsent.moved.retain(|id| !ids.contains(id));
            }
            // He copied them, or closed it.
            Some((_, Said::Closed(keys))) if shown.is_none() => {
                for key in keys {
                    self.unsent.closed.remove(&key);
                    self.drafts.remove(&key);
                }
                self.drafts_changed = true;
            }
            _ => {}
        }
        if shown.is_some() {
            return;
        }
        if !self.unsent.moved.is_empty() {
            let ids = self.unsent.moved.clone();
            let named: Vec<&str> = ids.iter().map(String::as_str).collect();
            let said = Status::new(format!(
                "New round on {}. What you had written is now in your answer to it, not sent.",
                named.join(", ")
            ));
            self.unsent.said = Some((said.at, Said::Moved(ids)));
            return self.frame.update(cx, |f, cx| f.report(said, cx));
        }
        if self.unsent.closed.is_empty() {
            return;
        }
        let told: Vec<DraftKey> = self.unsent.closed.iter().cloned().collect();
        let ids: Vec<&str> = told.iter().map(|key| &*key.1).collect();
        let mut said = Status::failure(format!(
            "{} closed before you sent your answer. What you had written was not sent.",
            ids.join(", ")
        ));
        let unsent = told.iter().filter_map(|key| self.drafts.get(key));
        let unsent: Vec<String> = unsent.map(written).filter(|w| !w.is_empty()).collect();
        if !unsent.is_empty() {
            let (unsent, at) = (unsent.join("\n\n"), said.at);
            let me = cx.weak_entity();
            said = said.action("Copy your words", move |_, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(unsent.clone()));
                let _ = me.update(cx, |app, cx| {
                    app.frame.update(cx, |f, cx| f.withdraw(at, cx));
                });
            });
        }
        self.unsent.said = Some((said.at, Said::Closed(told)));
        self.frame.update(cx, |f, cx| f.report(said, cx));
    }
}

/// All he wrote in `draft`: on the ask, on each question and at each mark.
pub(crate) fn written(draft: &Draft) -> String {
    let said = draft.grill.values().map(|said| &said.words);
    let marks = draft.marks.iter().flatten().map(|mark| &mark.text);
    let all = std::iter::once(&draft.words).chain(said).chain(marks);
    let all: Vec<&str> = (all.map(String::as_str))
        .filter(|words| !words.trim().is_empty())
        .collect();
    all.join("\n\n")
}

/// Puts what he wrote and attached before into `answer`, after what is
/// already there.
pub(crate) fn take_in(answer: &mut Draft, words: String, before: Draft) {
    if answer.words.trim().is_empty() {
        answer.words = words;
    } else if !words.is_empty() {
        answer.words = format!("{}\n\n{words}", answer.words.trim_end());
    }
    for file in before.attachments {
        if !answer.attachments.contains(&file) {
            answer.attachments.push(file);
        }
    }
    answer.file_names.extend(before.file_names);
    answer.on = answer.on.max(before.on);
}
