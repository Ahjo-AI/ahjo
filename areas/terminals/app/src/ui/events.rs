//! Telling the user what an agent reported (docs/protocol.md, Agent
//! events), as CHROTE tells it: the status line always, the toast, a tone, a
//! mark on the session's row and tab until he looks at it, and a desktop
//! notification while the window is not the active one. Looking is Peek, over
//! whichever page, or else the focused window of the terminal page, showing
//! the session while this window is active, or right after the user acted on the page or showed the
//! session (which needs no window manager to tell); it tells the node, so
//! every device agrees.

use super::page::Terminals;
use crate::store::sessions::{self, Key};
use ahjo_terminals_contract::{AgentEvent, Session};
use gpui::{App, Context, SystemNotification, Window};

impl Terminals {
    /// The sessions whose agent just reported.
    pub fn reported(&mut self, list: Vec<Session>, window: &mut Window, cx: &mut Context<Self>) {
        for s in &list {
            let Some(e) = &s.event else { continue };
            let title = sessions::report_title(s, e);
            let at = self.say(&title, false, None);
            self.told = Some((Key::of(s), at));
            if self.settings.event_toast {
                self.toast(&title, cx);
            }
            if self.settings.event_tone {
                crate::sound::play(e.kind);
            }
            if self.settings.event_desktop && !window.is_window_active() {
                let tag = Key::of(s).text();
                let page = self.me.clone();
                let clicked = tag.clone();
                self.host.notify(
                    SystemNotification {
                        tag: tag.into(),
                        title: title.into(),
                        body: e.summary.clone().into(),
                        actions: vec![],
                    },
                    move |window, cx| {
                        let _ =
                            page.update(cx, |p, cx| p.notification_clicked(&clicked, window, cx));
                    },
                    cx,
                );
            }
        }
    }

    /// The event a session's row and tab are marked with, while it is news
    /// and marks are on.
    pub fn marked<'a>(&self, s: &'a Session) -> Option<&'a AgentEvent> {
        sessions::news(s).filter(|_| self.settings.event_marks)
    }

    /// Whether a session bound in a window a tab shows is marked: it can
    /// be found in that tab.
    pub fn tab_marked(&self, tab: usize) -> bool {
        self.settings.workspace.tabs.get(tab).is_some_and(|tb| {
            tb.shown().iter().flat_map(|w| &w.sessions).any(|b| {
                self.fleet
                    .session(&b.key)
                    .is_some_and(|s| self.marked(s).is_some())
            })
        })
    }

    /// Tells the node the user is looking at the session in front of them,
    /// once per report: Peek's while it is open, over whichever page, else
    /// the focused window's. Runs as the page or Peek draws: a lookup and
    /// a compare.
    pub fn see_in_front(&mut self, window: &Window, cx: &App) {
        let acted = std::mem::take(&mut self.acted);
        if !(acted || window.is_window_active()) {
            return;
        }
        let in_front = match &self.peek {
            // Under another layer nobody sees it.
            Some(peek) => self.peek_on_top(cx).then(|| peek.key.clone()),
            None if self.shown => self.focused_key(),
            None => None,
        };
        let Some(key) = in_front else {
            return;
        };
        let Some(s) = self.fleet.session(&key) else {
            return;
        };
        let Some(e) = sessions::news(s) else {
            return;
        };
        let at = e.at;
        let told = self.seen_sent.insert(key.text(), at);
        if told != Some(at) {
            let s = s.clone();
            self.fleet.seen(&s, at);
        }
    }

    /// The user answered `k`: what the status line says it reported is
    /// over, so it goes at once rather than after a while.
    pub fn answered(&mut self, k: &Key, cx: &mut Context<Self>) {
        if self.told.as_ref().is_some_and(|(told, _)| told == k)
            && let Some((_, at)) = self.told.take()
        {
            self.host.withdraw(at, cx);
        }
    }

    /// A desktop notification was clicked: show its session here.
    fn notification_clicked(&mut self, tag: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.fleet.all.iter().find(|s| Key::of(s).text() == tag) else {
            return;
        };
        self.place(Key::of(s), window, cx);
    }
}
