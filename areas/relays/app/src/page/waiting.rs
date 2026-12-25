//! What is done to the board while an earlier write is being saved waits its
//! turn, one write after another, each made on the relay as the last one left
//! it. One that cannot be saved is named to the user.
use super::*;

pub(super) enum Waiting {
    /// `sent` is the open card, and what stood in its fields when this was asked.
    Board {
        patch: Box<RelayChange>,
        sent: Option<(String, EditorSnapshot)>,
    },
    Move {
        id: String,
        to: (f32, f32),
    },
    Place {
        kind: board::Kind,
        after: Option<String>,
    },
    Arrange,
}
impl Waiting {
    /// The same press again, while the first is still waiting. A card added
    /// is never one: two presses ask for two.
    fn repeats(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Board { patch: a, .. }, Self::Board { patch: b, .. }) => a == b && !adds_card(a),
            (Self::Move { id: a, to: x }, Self::Move { id: b, to: y }) => a == b && x == y,
            (Self::Arrange, Self::Arrange) => true,
            _ => false,
        }
    }
}

impl RelaysPage {
    pub(super) fn is_saving(&self) -> bool {
        self.writing || self.editor.as_ref().is_some_and(|e| e.busy)
    }
    /// Keeps `next` for when the write under way is over. The press that
    /// asked for that write, made again, is one press.
    pub(super) fn wait(&mut self, next: Waiting) {
        let last = (self.waiting.back().map(|(_, last)| last)).or(self.in_flight.as_ref());
        if !last.is_some_and(|last| last.repeats(&next)) {
            let what = match &next {
                Waiting::Board { patch, .. } => self.change_words(patch),
                Waiting::Move { id, .. } => self.move_words(id),
                Waiting::Place { .. } => "The new card".into(),
                Waiting::Arrange => "Arrange".into(),
            };
            self.waiting.push_back((what, next));
        }
    }
    /// Writes what waited, up to the first that starts a write; the end of
    /// that write comes back here.
    pub(super) fn write_waiting(&mut self, cx: &mut Context<Self>) {
        while !self.is_saving() {
            let Some((what, next)) = self.waiting.pop_front() else {
                return;
            };
            let is_place = matches!(next, Waiting::Move { .. } | Waiting::Arrange);
            let is_loaded = self.state.relay.is_some()
                && self.state.relay_etag.is_some()
                && (!is_place || self.state.layout_etag.is_some());
            if !is_loaded {
                self.say_not_saved(&what, "the relay was not loaded. Do it again.");
                cx.notify();
                continue;
            }
            // What the last write could not do stays said.
            match next {
                Waiting::Board { patch, sent } => {
                    let is_gone = deleted_card(&patch).is_some_and(|id| !self.on_board(id));
                    if !is_gone {
                        self.write_board_sent(*patch, WriteMode::Queued, sent, cx);
                    }
                }
                Waiting::Move { id, to } => self.move_waited(&id, to, cx),
                Waiting::Place { kind, after } => {
                    self.place_now(kind, after.as_deref(), WriteMode::Queued, cx);
                }
                Waiting::Arrange => self.arrange_now(cx),
            }
        }
    }
    /// The first of what is not known to be written, by name: what waits,
    /// else the save under way, which may yet be refused.
    pub(super) fn not_written_yet(&self) -> Option<String> {
        let is_staffing = !self.staff_pending.is_empty();
        (is_staffing.then(|| "The staffing".to_owned()))
            .or_else(|| self.waiting.front().map(|(what, _)| what.clone()))
            .or_else(|| {
                self.is_saving().then(|| match &self.in_flight {
                    Some(Waiting::Board { patch, .. }) => self.change_words(patch),
                    Some(Waiting::Move { id, .. }) => self.move_words(id),
                    _ => "The change being saved".into(),
                })
            })
    }
    /// Where cards were let go whose places are still to be saved, in turn.
    pub(super) fn places_unsaved(&self) -> impl Iterator<Item = (&str, (f32, f32))> {
        (self.in_flight.iter())
            .chain(self.waiting.iter().map(|(_, next)| next))
            .filter_map(|next| match next {
                Waiting::Move { id, to } => Some((id.as_str(), *to)),
                _ => None,
            })
    }
    pub(super) fn say_not_saved(&mut self, what: &str, why: &str) {
        self.say_refused(format!("{what} was not saved: {why}"));
    }
    /// Adds to what was refused already: several can be in a row. No other
    /// message takes its place.
    pub(super) fn say_refused(&mut self, words: String) {
        if let Some(leaving) = &mut self.leaving {
            leaving.is_refused = true;
        }
        match self.refused.iter_mut().find(|(said, _)| *said == words) {
            Some((_, times)) => *times += 1,
            None => self.refused.push((words, 1)),
        }
    }
    /// The user makes a change: with nothing being saved, what was refused
    /// before it is past.
    pub(super) fn new_change(&mut self) {
        if !self.is_saving() {
            self.refused.clear();
        }
    }
    /// What was refused, to read and copy as one.
    pub(super) fn refused_words(&self) -> Option<String> {
        let relay = self.state.relay.as_ref();
        let each = self.refused.iter().map(|(words, times)| {
            let words = crate::store::validation::plain_error(relay, words);
            match times {
                1 => words,
                _ => format!("{words} ({times} times)"),
            }
        });
        (!self.refused.is_empty()).then(|| each.collect::<Vec<_>>().join(" "))
    }
    pub(super) fn move_words(&self, id: &str) -> String {
        format!("The move of “{}”", self.name_of(id))
    }
    pub(super) fn change_words(&self, patch: &RelayChange) -> String {
        if let Some(id) = deleted_card(patch) {
            return format!("The delete of “{}”", self.name_of(id));
        }
        match patch {
            RelayChange::CreateWire { from, .. }
            | RelayChange::MoveWire { from, .. }
            | RelayChange::DeleteWire { from, .. } => {
                let card = from.split(':').next().unwrap_or(from);
                format!("The wire from “{}”", self.name_of(card))
            }
            RelayChange::StaffSeat { .. } => "The staffing".into(),
            _ => "An edit".into(),
        }
    }
    fn name_of(&self, id: &str) -> String {
        let relay = self.state.relay.as_ref();
        relay.map_or(id, |relay| relay.card_name(id)).to_owned()
    }
}

fn adds_card(patch: &RelayChange) -> bool {
    matches!(
        patch,
        RelayChange::CreateStep { .. }
            | RelayChange::CreateInputCard { .. }
            | RelayChange::CreateGate { .. }
            | RelayChange::CreateEnd { .. }
    )
}

/// The card `patch` takes off the board.
pub(super) fn deleted_card(patch: &RelayChange) -> Option<&str> {
    match patch {
        RelayChange::DeleteStep { id }
        | RelayChange::DeleteInputCard { id }
        | RelayChange::DeleteGate { id }
        | RelayChange::DeleteEnd { id } => Some(id),
        _ => None,
    }
}
