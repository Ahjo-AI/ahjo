//! Whose words this area draws, and where ([`SessionsDrawn`]), published
//! for a report to name the sessions its window showed (ADR 0008).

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
        name: s.name.clone(),
    }
}

fn keyed(at: DrawnAt, key: &Key) -> Drawn {
    Drawn {
        at,
        node: key.node.clone(),
        name: key.name.clone(),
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
            // Its name is known once a session list held its pane.
            let Some(of) = &m.of else { continue };
            let of = Drawn {
                at: DrawnAt::Panel(surface::FIND),
                node: m.node.clone(),
                name: of.name.clone(),
            };
            if !drawn.contains(&of) {
                drawn.push(of);
            }
        }
        if self.diagram.as_ref().is_some_and(|v| v.upgrade().is_some()) {
            let at = DrawnAt::Panel(super::tiles::pictures::DIAGRAM);
            drawn.extend(self.diagram_of.as_ref().map(|key| keyed(at, key)));
        }
        let printed_by = self.send.printed_by.as_ref();
        drawn.extend(printed_by.map(|key| keyed(DrawnAt::Panel(surface::SEND), key)));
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
                Some(keyed(DrawnAt::Page, key))
            }
            TileState::Lost(_) | TileState::Silent(_) => {
                self.bound_pane_screen(i)?;
                let session = sessions::find(&self.fleet.all, key)?;
                Some(listed(DrawnAt::Page, session))
            }
            TileState::Empty | TileState::Connecting(_) => None,
        }
    }
}
