//! Whose words this area draws, and where ([`SessionsDrawn`]), published
//! for a report to judge its picture by (ADR 0008). A surface that starts
//! drawing what a session printed or reported is named here, or a report's
//! picture can show a private workspace's session.

use super::page::Terminals;
use super::surface;
use crate::store::sessions::{self, Key};
use crate::store::workspace::{Binding, TileState};
use ahjo_terminals_contract::Session;
use ahjo_terminals_contract::drawn::{Drawn, DrawnAt, SessionsDrawn};
use gpui::Context;

fn listed(at: DrawnAt, s: &Session) -> Drawn {
    Drawn {
        at,
        node: s.node.clone(),
        id: s.id.clone(),
        name: s.name.clone(),
        private: s.private,
        ended: false,
    }
}

/// A session its node does not list: private for all anyone can say.
fn unknown(at: DrawnAt, node: &str) -> Drawn {
    Drawn {
        at,
        node: node.into(),
        id: String::new(),
        name: String::new(),
        private: None,
        ended: true,
    }
}

impl Terminals {
    pub(super) fn publish_drawn(&mut self, cx: &mut Context<Self>) {
        let drawn = SessionsDrawn {
            page: crate::PAGE,
            drawn: self.drawn(),
        };
        if let Err(e) = self.host.publish(drawn, cx) {
            self.report(&e.message, true, None);
        }
    }

    fn drawn(&self) -> Vec<Drawn> {
        let ws = &self.settings.workspace;
        let tiles = (0..ws.windows().len())
            .filter(|i| ws.maximized().is_none_or(|filling| filling == *i))
            .filter_map(|i| self.drawn_in_tile(i, ws.shown(i)?));
        let mut drawn: Vec<Drawn> = tiles.collect();
        for s in &self.fleet.all {
            // A row says what its session asks or last reported.
            let (asks, mark) = self.row_marks(s);
            let words = asks.or(mark.map(|e| e.summary));
            if words.is_some_and(|w| !w.trim().is_empty()) {
                drawn.push(listed(DrawnAt::LeftColumn, s));
            }
            drawn.push(listed(DrawnAt::Layer(surface::OVERVIEW), s));
        }
        // Peek draws nothing of a session that is gone.
        let peeked = self.peek.as_ref().and_then(|p| self.fleet.session(&p.key));
        drawn.extend(peeked.map(|s| listed(DrawnAt::Layer(surface::PEEK), s)));
        for m in self
            .fleet
            .found()
            .map_or(Vec::new(), |(matches, _)| matches)
        {
            let at = DrawnAt::Panel(surface::FIND);
            let live = self.fleet.session_of_pane(&m.node, m.pane);
            let of = match live.filter(|_| !m.ended) {
                Some(s) => listed(at, s),
                None => unknown(at, &m.node),
            };
            if !drawn.contains(&of) {
                drawn.push(of);
            }
        }
        let mut printed = |at, of: Option<&Key>| {
            drawn.push(match of.and_then(|k| self.fleet.session(k)) {
                Some(s) => listed(at, s),
                None => unknown(at, of.map_or("", |k| &k.node)),
            });
        };
        if self.diagram.as_ref().is_some_and(|v| v.upgrade().is_some()) {
            let at = DrawnAt::Panel(super::tiles::pictures::DIAGRAM);
            printed(at, self.diagram_of.as_ref());
        }
        if let Some(of) = &self.send.printed_by {
            printed(DrawnAt::Panel(surface::SEND), of.as_ref());
        }
        drawn
    }

    /// The session whose screen window `i` of the tab shown draws, if any:
    /// a live one's, or the last one kept of one that ended or is away.
    fn drawn_in_tile(&self, i: usize, bound: &Binding) -> Option<Drawn> {
        let key: &Key = &bound.key;
        match self.fleet.tile(Some(bound)) {
            TileState::Live { session, .. } => Some(listed(DrawnAt::Page, session)),
            TileState::Ended(_) => {
                self.fleet.ended_screen(key, bound.pane)?;
                Some(Drawn {
                    at: DrawnAt::Page,
                    node: key.node.clone(),
                    id: String::new(),
                    name: key.name.clone(),
                    // It may have gone into a private workspace after it was
                    // last listed, and no node can say now.
                    private: None,
                    ended: true,
                })
            }
            TileState::Lost(_) => {
                self.bound_pane_screen(i)?;
                let session = sessions::find(&self.fleet.all, key)?;
                Some(listed(DrawnAt::Page, session))
            }
            TileState::Empty | TileState::Connecting(_) => None,
        }
    }
}
