//! A relay sketched in seconds: what it is for and a few rough steps,
//! laid out as Input, the steps one after another, and Done. Nobody does
//! the steps yet; an agent reading the annotation staffs and briefs them.
use crate::Relays;
use ahjo_core::Error;
use ahjo_relays_contract::{
    self as wire, CommentKind, CommentPatch, LayoutPatch, Precondition, RelayChange,
};

/// The rough steps written one per line (or separated by `;`), trimmed,
/// with the empty ones left out.
pub(crate) fn steps(text: &str) -> Vec<String> {
    text.split(['\n', ';'])
        .map(str::trim)
        .filter(|step| !step.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Fill the new, empty relay `slug` with `steps` chained from its Input
/// to a Done end, and keep `about`, what it is for, as an annotation. Creating a sketch is
/// all or nothing: on a failure the half-made relay is removed with its
/// archive, and the error says so.
pub(crate) fn fill(
    m: &Relays,
    id: &str,
    slug: &str,
    steps: &[String],
    about: &str,
    actor: &str,
) -> Result<(), Error> {
    let Err(error) = sketch(m, id, steps, about, actor) else {
        return Ok(());
    };
    let message = match discard(m, id) {
        Ok(()) => format!(
            "{}; the relay was not created and nothing of it is left, so create it again once that is put right",
            error.message
        ),
        Err(left) => format!(
            "{}; the half-made relay {slug} could not be removed ({}), so delete it with `ahjo relay delete {slug}` before creating it again",
            error.message, left.message
        ),
    };
    m.changed();
    Err(Error::new(error.code, message))
}

/// Remove the relay `slug` this sketch made, archive and all.
fn discard(m: &Relays, id: &str) -> Result<(), Error> {
    let current = m.store.relay_edit(id)?;
    let deleted = m.store.delete_relay(
        id,
        Precondition {
            rev: current.relay.rev,
            etag: current.etag,
        },
    )?;
    m.store
        .remove_relay_archive(&deleted.slug, &deleted.archive_id)?;
    Ok(())
}

fn sketch(m: &Relays, id: &str, steps: &[String], about: &str, actor: &str) -> Result<(), Error> {
    if !steps.is_empty() {
        let current = m.store.relay_edit(id)?;
        let mut cards = vec![RelayChange::CreateInputCard {
            title: "Input".into(),
            goal: String::new(),
            files: Vec::new(),
            x: 0,
            y: 0,
        }];
        cards.extend(steps.iter().map(|title| RelayChange::CreateStep {
            formation: wire::Formation::Solo,
            title: title.clone(),
            x: 0,
            y: 0,
        }));
        cards.push(RelayChange::CreateEnd {
            title: "Done".into(),
            outcome: wire::EndOutcome::Done,
            x: 0,
            y: 0,
        });
        let edited = m.store.patch_batch(
            id,
            Precondition {
                rev: current.relay.rev,
                etag: current.etag,
            },
            cards,
            actor,
        )?;
        let input = &edited.relay.input_cards[current.relay.input_cards.len()];
        let end = &edited.relay.ends[current.relay.ends.len()];
        let mut from = format!("{}:{}", input.id, wire::INPUT_CARD_OUT);
        let mut wires = Vec::with_capacity(steps.len() + 1);
        for step in &edited.relay.steps[current.relay.steps.len()..] {
            wires.push(wire_change(
                from,
                format!("{}:{}", step.id, step.inputs[0].id),
            ));
            from = format!("{}:{}", step.id, step.outputs[0].id);
        }
        wires.push(wire_change(from, format!("{}:{}", end.id, wire::END_IN)));
        let edited = m.store.patch_batch(
            id,
            Precondition {
                rev: edited.relay.rev,
                etag: edited.etag,
            },
            wires,
            actor,
        )?;
        let layout = m.store.layout_edit(id)?;
        let arranged = ahjo_relay_engine::arrange(&edited.relay, &layout.layout);
        m.store
            .patch_layout(id, &layout.etag, LayoutPatch::Arranged(arranged.cards))?;
    }
    if !about.trim().is_empty() {
        let current = m.store.comments_edit(id)?;
        m.store.patch_comments(
            id,
            &current.etag,
            CommentPatch::Add {
                kind: CommentKind::Annotation,
                on: wire::ON_RELAY.into(),
                by: ahjo_relays_contract::actor_from(actor),
                text: about.trim_end().into(),
            },
        )?;
    }
    Ok(())
}

fn wire_change(from: String, to: String) -> RelayChange {
    RelayChange::CreateWire {
        from,
        to,
        id: String::new(),
        join_if_occupied: false,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn rough_steps_are_lines_or_semicolons() {
        assert_eq!(
            super::steps("Gather PRs\n\n  Draft ; Review\n"),
            ["Gather PRs", "Draft", "Review"]
        );
    }
}
