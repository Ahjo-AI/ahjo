//! Relay validation: every problem that would stop a run, so authoring
//! can accept drafts and a run start names what they still need.
//!
//! The finding codes and their rules are Archon's (`relay validate`, which
//! runs its admission check over the whole relay). Each check lives in its
//! own file; this one runs them and sorts the report.

mod cards;
mod files;
pub(crate) mod inputs;
mod limits;
mod outputs;
mod staffing;
mod steps;
mod wiring;

use crate::SavedAgentStore;
use crate::harness::Harnesses;
use ahjo_relay_model::{Relay, Report};

/// Validates a whole relay. Agent definitions come from `agents`, and what each
/// harness model accepts from `harnesses`.
pub fn validate(relay: &Relay, agents: &SavedAgentStore, harnesses: &Harnesses) -> Report {
    let mut report = Report::default();
    let errors = &mut report.errors;
    errors.extend(wiring::wire_findings(relay));
    errors.extend(wiring::gate_findings(relay));
    errors.extend(steps::shape_findings(relay));
    errors.extend(steps::seat_id_findings(relay));
    errors.extend(steps::node_findings(relay));
    errors.extend(cards::findings(relay));
    let (limit_errors, limit_warnings) = limits::findings(relay);
    errors.extend(limit_errors);
    errors.extend(wiring::route_findings(relay));
    errors.extend(wiring::unfed_input_findings(relay));
    errors.extend(inputs::findings(relay));
    errors.extend(outputs::port_kind_findings(relay));
    errors.extend(outputs::relay_output_findings(relay));
    errors.extend(wiring::input_card_findings(relay));
    errors.extend(staffing::findings(relay, agents, harnesses));

    let warnings = &mut report.warnings;
    warnings.extend(limit_warnings);
    warnings.extend(wiring::unreachable_findings(relay));
    warnings.extend(files::findings(relay));
    warnings.extend(wiring::not_runnable_findings(relay));
    report.sort();
    report
}

/// "Brief sign-off's", or "Research notes'" for a name ending in s.
fn possessive(name: &str) -> String {
    if name.ends_with(['s', 'S']) {
        format!("{name}'")
    } else {
        format!("{name}'s")
    }
}

/// Capabilities the runtime cannot execute, independent of incomplete drafts.
pub(crate) fn unsupported(relay: &Relay) -> Vec<ahjo_relay_model::Finding> {
    let findings: Vec<_> = steps::shape_findings(relay)
        .into_iter()
        .filter(|finding| finding.code == ahjo_relay_model::Code::UnsupportedStep)
        .collect();
    findings
}
