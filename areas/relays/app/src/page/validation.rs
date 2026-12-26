//! Keep Run's emphasis tied to a current node-side validation result.
use super::*;
use crate::store::validation::Key;
use ahjo_relays_contract::{Relay, commands::RelayValidate};

/// How many rows' height the to-do list under the board takes at most.
const TODO_ROWS: f32 = 4.;

impl RelaysPage {
    fn validation_key(&self) -> Option<Key> {
        let (node, slug) = self.state.selected.as_ref()?;
        let relay = self.state.relay.as_ref()?;
        Some(Key {
            node: node.clone(),
            slug: slug.clone(),
            rev: relay.rev,
            etag: self.state.relay_etag.clone()?,
        })
    }
    /// Errors and warnings for the saved, current relay. Never paint an old
    /// report on a changed definition or on a run's frozen canvas.
    pub(super) fn canvas_findings(&self) -> Vec<(ahjo_relays_contract::Finding, bool)> {
        if self.writing || self.is_showing_run() {
            return Vec::new();
        }
        let Some(key) = self.validation_key() else {
            return Vec::new();
        };
        if self
            .state
            .nodes
            .get(&key.node)
            .and_then(|feed| feed.relays.as_ref())
            .and_then(|list| list.iter().find(|item| item.slug == key.slug))
            .and_then(|item| item.rev)
            .is_some_and(|rev| rev != key.rev)
        {
            return Vec::new();
        }
        let Some(report) = self.validation.report(&key) else {
            return Vec::new();
        };
        report
            .errors
            .iter()
            .cloned()
            .map(|finding| (finding, true))
            .chain(
                report
                    .warnings
                    .iter()
                    .cloned()
                    .map(|finding| (finding, false)),
            )
            .collect()
    }
    /// What stands between the relay and a run: its errors, and the
    /// warning that no Input leads anywhere.
    pub(super) fn todo(&self, relay: &Relay) -> Vec<(String, Vec<ahjo_relays_contract::Finding>)> {
        crate::store::validation::todo_lines(
            relay,
            self.canvas_findings()
                .into_iter()
                .filter(|(finding, error)| {
                    *error || finding.code == ahjo_relays_contract::Code::RelayNotRunnable
                })
                .map(|(finding, _)| finding),
        )
    }
    /// What the relay still lacks, below the canvas so it never covers a
    /// card: one plain line per thing to do, gone once it is done.
    pub(super) fn todo_band(&self, t: &ahjo_app_kit::theme::Theme, relay: &Relay) -> Option<Div> {
        let lines = self.todo(relay);
        if lines.is_empty() {
            return None;
        }
        let heading = format!("{} to do before it can run", lines.len());
        // A long list scrolls inside a few lines' height, so the board
        // above keeps its room.
        let mut list = pane::scroll("canvas-findings-list")
            .debug_selector(|| "canvas-findings-list".into())
            .max_h(px(size::ROW * TODO_ROWS));
        for (line, found) in lines {
            let shown = format!("validation-display-{line}");
            let mut row = div()
                .debug_selector(move || shown.clone())
                .text_color(t.text)
                .child(line);
            for finding in found {
                let selector =
                    format!("validation-message-{}-{}", finding.card_id, finding.message);
                row = row.child(div().debug_selector(move || selector.clone()));
            }
            list = list.child(row);
        }
        Some(
            div()
                .debug_selector(|| "canvas-findings".into())
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(size::RADIUS))
                .px(px(PAD))
                .py(px(TAB_GAP))
                .border_t_1()
                .border_color(t.divider)
                .bg(t.surface)
                .child(div().text_color(t.text2).child(heading))
                .child(list),
        )
    }
    /// Whether a run of the relay as saved could start.
    pub(super) fn relay_run_ready(&self) -> bool {
        if self.writing || self.is_showing_run() {
            return false;
        }
        let Some(key) = self.validation_key() else {
            return false;
        };
        let Some(input) = (self.state.relay.as_ref()).and_then(|m| m.input_cards.first()) else {
            return false;
        };
        if self
            .state
            .nodes
            .get(&key.node)
            .and_then(|feed| feed.relays.as_ref())
            .and_then(|list| list.iter().find(|item| item.slug == key.slug))
            .and_then(|item| item.rev)
            .is_some_and(|rev| rev != key.rev)
        {
            return false;
        }
        self.validation.runnable(&key, &input.id)
    }
    pub(super) fn validation_complete(&self) -> bool {
        self.validation_key()
            .is_some_and(|key| self.validation.complete(&key))
    }
    pub(super) fn validation_failed(&self) -> bool {
        self.validation_key()
            .is_some_and(|key| self.validation.failed(&key))
    }
    pub(super) fn sync_validation(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.validation_key() else {
            self.validation.clear();
            return;
        };
        if !self
            .host
            .nodes(cx)
            .iter()
            .any(|node| node.id.as_str() == key.node)
        {
            self.validation.clear();
            return;
        }
        let Some(request_generation) = self.validation.begin(key.clone()) else {
            return;
        };
        let asked = self.host.call(
            NodeId(key.node.clone()),
            RelayValidate {
                relay: key.slug.clone(),
            },
            cx,
        );
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |page, cx| {
                if page.generation != generation || page.validation_key().as_ref() != Some(&key) {
                    return;
                }
                page.validation.finish(
                    &key,
                    request_generation,
                    answer.map_err(|error| error.message),
                );
                cx.notify();
            });
        })
        .detach();
    }
}
