//! What Close work does to the sessions started for a Completion notice's
//! work: the node says which would end and which stay, he sees that before
//! he presses, and once the desk has closed the notice they are ended. A
//! session he was not shown is never ended unasked.

use crate::app::{DeskApp, Key};
use crate::desk::{self, End, WorkSession};
use ahjo_app_kit::Error;
use ahjo_app_kit::frame::Status;
use gpui::Context;

/// What the node said Close work would do.
#[derive(Clone, Debug, PartialEq)]
pub enum Ends {
    Reading,
    Read(Vec<WorkSession>),
    Failed(String),
}

/// How ending the sessions came out.
enum Ended {
    /// None was ended: these would be too, and he was not shown them.
    Unseen(Vec<WorkSession>),
    Done(Vec<WorkSession>),
}

impl Ends {
    /// The sessions he sees will end.
    pub fn shown(&self) -> Vec<String> {
        match self {
            Ends::Read(all) => ids(all.iter().filter(|s| s.ends)),
            _ => vec![],
        }
    }
}

fn ids<'a>(of: impl Iterator<Item = &'a WorkSession>) -> Vec<String> {
    of.map(|s| s.session.clone()).collect()
}

/// The sessions that would end and that he was not shown.
fn unseen(now: &[WorkSession], shown: &[String]) -> Vec<WorkSession> {
    now.iter()
        .filter(|s| s.ends && !shown.contains(&s.session))
        .cloned()
        .collect()
}

/// What to say once the sessions were ended, and whether it is a failure:
/// one he was told would end and that stays is.
fn said(id: &str, title: &str, done: &[WorkSession], shown: &[String]) -> (String, bool) {
    let names = |ends: bool| {
        done.iter()
            .filter(move |s| s.ends == ends)
            .map(|s| s.name.clone())
            .collect::<Vec<_>>()
    };
    let ended = names(true);
    let left: Vec<String> = done
        .iter()
        .filter(|s| !s.ends && shown.contains(&s.session))
        .map(|s| format!("{} stays: {}", s.name, s.why))
        .collect();
    if !left.is_empty() {
        return (format!("{id} is closed, but {}", left.join("; ")), true);
    }
    let mut words = format!("Closed · {title}");
    if !ended.is_empty() {
        words.push_str(&format!(" · ended {}", ended.join(", ")));
    }
    (words, false)
}

impl DeskApp {
    /// What Close work would do to the sessions of the notice in front.
    pub fn ends(&self) -> Option<&Ends> {
        let key = self.current.as_ref()?;
        self.ends.get(&(key.clone(), self.ask(key)?.round()))
    }

    /// Asks the node again what Close work on the notice in front would
    /// end. What it said of this round before stays in sight meanwhile.
    pub(crate) fn read_ends(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.current.clone() else {
            return;
        };
        let Some(ask) = self.ask(&key).filter(|a| a.is_notice() && a.is_open()) else {
            return;
        };
        let (bead, key) = (ask.bead.clone(), (key, ask.round()));
        if !self.ends_reading.insert(key.clone()) {
            return;
        }
        self.ends.entry(key.clone()).or_insert(Ends::Reading);
        let node = self.config.node();
        cx.spawn(async move |this, cx| {
            let got = desk::off(desk::end_work(node, bead, End::Check)).await;
            let _ = this.update(cx, |app, cx| {
                app.ends_reading.remove(&key);
                let now = match got {
                    Ok(all) => Ends::Read(all),
                    Err(e) => Ends::Failed(e.message),
                };
                app.ends.insert(key, now);
                cx.notify();
            });
        })
        .detach();
    }

    /// The desk has closed the notice `key`: the sessions he was `shown`
    /// end, and no others. When more would end, none does until he has read
    /// their names and said so. A failure is said with a way to try again;
    /// the notice stays closed.
    pub(crate) fn end_work(&mut self, key: Key, shown: Vec<String>, cx: &mut Context<Self>) {
        let Some(ask) = self.ask(&key).cloned() else {
            return;
        };
        if !self.ending.insert(key.clone()) {
            return;
        }
        self.follows();
        let node = self.config.node();
        let named = shown.clone();
        cx.spawn(async move |this, cx| {
            let bead = ask.bead.clone();
            let done = desk::off(async move {
                let now = desk::end_work(node.clone(), bead.clone(), End::Check).await?;
                let more = unseen(&now, &named);
                if !more.is_empty() {
                    return Ok(Ended::Unseen(more));
                }
                if !now.iter().any(|s| s.ends) {
                    return Ok(Ended::Done(now));
                }
                let done = desk::end_work(node, bead, End::Only(named)).await?;
                Ok::<_, Error>(Ended::Done(done))
            })
            .await;
            let _ = this.update(cx, |app, cx| {
                app.ending.remove(&key);
                let (words, act, next) = match done {
                    Ok(Ended::Done(done)) => match said(&ask.id, &ask.title, &done, &shown) {
                        (words, false) => {
                            app.toast(words, cx);
                            return app.followed(true, cx);
                        }
                        (words, true) => (words, "Try again", shown),
                    },
                    Ok(Ended::Unseen(more)) => {
                        let names: Vec<&str> = more.iter().map(|s| s.name.as_str()).collect();
                        let words = format!(
                            "{} is closed, and no session was ended yet: the notice had not named {}",
                            ask.id,
                            names.join(", ")
                        );
                        let all = shown.into_iter().chain(ids(more.iter())).collect();
                        (words, "End the sessions", all)
                    }
                    Err(e) => (
                        format!(
                            "{} is closed, but its sessions were not ended: {}",
                            ask.id, e.message
                        ),
                        "Try again",
                        shown,
                    ),
                };
                app.followed(false, cx);
                let me = cx.weak_entity();
                let status = Status::failure(words);
                let at = status.at;
                let status = status.action(act, move |_, cx| {
                    let (key, next) = (key.clone(), next.clone());
                    let _ = me.update(cx, |app, cx| {
                        // Trying again, what it said no longer stands.
                        app.frame.update(cx, |f, cx| f.withdraw(at, cx));
                        app.end_work(key, next, cx);
                    });
                });
                app.frame.update(cx, |f, cx| f.report(status, cx));
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(name: &str, ends: bool, why: &str) -> WorkSession {
        WorkSession {
            session: format!("${name}"),
            name: name.into(),
            ends,
            why: why.into(),
        }
    }

    #[test]
    fn a_session_he_was_not_shown_is_named_not_ended() {
        let now = [
            s("lead", true, ""),
            s("late", true, ""),
            s("art", false, "busy"),
        ];
        let shown = Ends::Read(vec![s("lead", true, ""), s("art", false, "busy")]).shown();
        assert_eq!(unseen(&now, &shown), [s("late", true, "")]);
        assert_eq!(unseen(&now, &Ends::Reading.shown()).len(), 2);
        assert!(unseen(&now[..1], &shown).is_empty());
    }

    #[test]
    fn it_says_what_ended_and_fails_on_one_that_should_have() {
        let shown = vec!["$lead".to_string()];
        let (words, failed) = said(
            "AH1",
            "The hut",
            &[s("lead", true, ""), s("art", false, "its agent is working")],
            &shown,
        );
        assert_eq!(
            (words.as_str(), failed),
            ("Closed · The hut · ended lead", false)
        );
        assert_eq!(said("AH1", "The hut", &[], &[]).0, "Closed · The hut");
        let (words, failed) = said(
            "AH1",
            "The hut",
            &[s("lead", false, "its agent is working")],
            &shown,
        );
        assert!(failed);
        assert_eq!(words, "AH1 is closed, but lead stays: its agent is working");
    }
}
