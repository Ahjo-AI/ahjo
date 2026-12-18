//! Construct graph cards with Archon's default shape.
use crate::Error;
use ahjo_relay_model::{
    End, EndOutcome, Formation, Gate, GateKind, InputCard, Port, Relay, RelayChange, Seat, Step,
    UserChannel,
};
use serde::Serialize;
use toml_edit::{ArrayOfTables, DocumentMut, Item};

pub(crate) fn append<T: Serialize>(
    doc: &mut DocumentMut,
    key: &str,
    card: &T,
) -> Result<(), Error> {
    let table = toml_edit::ser::to_document(card)
        .map_err(|e| Error::new("invalid_definition", e.to_string()))?
        .into_table();
    crate::write::table_arrays(doc, &[key]);
    if !doc.contains_key(key) {
        doc[key] = Item::ArrayOfTables(ArrayOfTables::new());
    }
    let array = doc[key].as_array_of_tables_mut().ok_or_else(|| {
        Error::new(
            "invalid_definition",
            format!("{key} is not an array of tables"),
        )
    })?;
    array.push(table);
    Ok(())
}

pub(crate) fn file_refs(files: &mut Vec<String>) -> Result<(), Error> {
    for file in files.iter_mut() {
        *file = file.trim().into();
    }
    files.retain(|file| !file.is_empty());
    for file in files.iter() {
        let windows_absolute = file.starts_with("\\\\")
            || (file.len() >= 3
                && file.as_bytes()[0].is_ascii_alphabetic()
                && file.as_bytes()[1] == b':'
                && matches!(file.as_bytes()[2], b'/' | b'\\'));
        if !std::path::Path::new(file).is_absolute() && !windows_absolute {
            return Err(Error::new(
                "relative_file_reference",
                format!("file {file:?} is relative: use an absolute path"),
            ));
        }
    }
    Ok(())
}

pub(crate) fn apply(
    doc: &mut DocumentMut,
    _relay: &Relay,
    patch: RelayChange,
) -> Result<ahjo_relay_model::LayoutCard, Error> {
    match patch {
        RelayChange::CreateInputCard {
            title,
            goal,
            mut files,
            user_channel,
            x,
            y,
        } => {
            file_refs(&mut files)?;
            let card = InputCard {
                id: crate::authoring::id("inp")?,
                title: if title.is_empty() {
                    "Input".into()
                } else {
                    title
                },
                goal,
                files,
                user_channel: if user_channel == UserChannel::Notify {
                    UserChannel::Unset
                } else {
                    user_channel
                },
                ..InputCard::default()
            };
            append(doc, "input_card", &card)?;
            Ok(ahjo_relay_model::LayoutCard { id: card.id, x, y })
        }
        RelayChange::CreateStep {
            mut formation,
            mut title,
            x,
            y,
        } => {
            let (default_title, seats): (&str, &[(&str, bool)]) = match formation {
                Formation::Unset | Formation::Solo => {
                    formation = Formation::Solo;
                    ("Solo step", &[("Agent", false)])
                }
                Formation::Peer => ("Peer huddle", &[("Peer", false), ("Peer", false)]),
                Formation::Orchestrated => (
                    "Orchestration",
                    &[("Orchestrator", true), ("Agent", false), ("Agent", false)],
                ),
            };
            if title.is_empty() {
                title = default_title.into();
            }
            let mut card = Step {
                id: crate::authoring::id("step")?,
                formation,
                title,
                ..Step::default()
            };
            card.inputs.push(Port {
                id: crate::authoring::id("port")?,
                label: "Input".into(),
                ..Port::default()
            });
            card.outputs.push(Port {
                id: crate::authoring::id("port")?,
                label: "Output".into(),
                ..Port::default()
            });
            for (label, lead) in seats {
                card.seats.push(Seat {
                    id: crate::authoring::id("seat")?,
                    label: (*label).into(),
                    lead: *lead,
                    ..Seat::default()
                });
            }
            append(doc, "step", &card)?;
            Ok(ahjo_relay_model::LayoutCard { id: card.id, x, y })
        }
        RelayChange::CreateGate {
            title,
            mut kinds,
            criterion,
            check,
            check_version,
            check_value,
            files,
            x,
            y,
        } => {
            if kinds.is_empty() {
                kinds.push(GateKind::Judge);
            }
            let mut card = Gate {
                id: crate::authoring::id("gate")?,
                title: if title.is_empty() {
                    "Review gate".into()
                } else {
                    title
                },
                kinds,
                criterion,
                check,
                check_version,
                check_value,
                files,
            };
            crate::authoring_controls::check_gate(&mut card)?;
            append(doc, "gate", &card)?;
            Ok(ahjo_relay_model::LayoutCard { id: card.id, x, y })
        }
        RelayChange::CreateEnd {
            mut title,
            mut outcome,
            x,
            y,
        } => {
            title = title.trim().into();
            if outcome == EndOutcome::Unset {
                outcome = EndOutcome::Done;
            }
            if title.is_empty() {
                title = end_title(outcome).into();
            }
            let card = End {
                id: crate::authoring::id("end")?,
                title,
                outcome,
            };
            append(doc, "end", &card)?;
            Ok(ahjo_relay_model::LayoutCard { id: card.id, x, y })
        }
        _ => unreachable!(),
    }
}

/// What an End left without a title is called.
pub(crate) fn end_title(outcome: EndOutcome) -> &'static str {
    match outcome {
        EndOutcome::Desk => "Desk ask",
        EndOutcome::Rejected => "Rejected",
        EndOutcome::Done | EndOutcome::Unset => "Done",
    }
}
