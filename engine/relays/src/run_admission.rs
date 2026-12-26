//! Findings for the portion of a relay reached by a new run.
use crate::graph::{endpoint_card, reachable};
use crate::{Harnesses, SavedAgentStore, input_findings, validate};
use ahjo_relay_model::{Code, Finding, Relay, Report};
use std::collections::{BTreeMap, HashSet};

/// Scope is the Input card or selected step. Input values are checked in
/// the same report as the graph so the caller can repair all problems at once.
pub fn run_admission(
    relay: &Relay,
    agents: &SavedAgentStore,
    harnesses: &Harnesses,
    root: &str,
    step: bool,
    inputs: &BTreeMap<String, String>,
) -> Report {
    let selected: HashSet<String> = if step {
        HashSet::from([root.to_owned()])
    } else {
        reachable(relay, root)
    };
    let wire_ids: HashSet<&str> = relay
        .wires
        .iter()
        .filter(|c| {
            selected.contains(endpoint_card(&c.from)) || selected.contains(endpoint_card(&c.to))
        })
        .map(|c| c.id.as_str())
        .collect();
    let in_scope = |finding: &Finding| match finding.code {
        Code::UnsupportedStep
        | Code::InvalidStepFormation
        | Code::InvalidStepShape
        | Code::StepWithoutSeats
        | Code::OrchestratedLead
        | Code::SeveralInputCards
        | Code::InvalidRelayInput
        | Code::InvalidLimit
        | Code::UnstaffedSeat
        | Code::InvalidSeatSettings
        | Code::UnavailableSavedAgent
        | Code::ArchivedSavedAgent => true,
        // A single step's run is handed every input itself.
        Code::RouteLeadsNowhere | Code::InputWithoutProducer if step => false,
        _ => selected.contains(&finding.card_id) || wire_ids.contains(finding.card_id.as_str()),
    };
    let validation = validate(relay, agents, harnesses);
    let mut report = Report::default();
    report
        .errors
        .extend(validation.errors.into_iter().filter(&in_scope));
    for finding in validation.warnings {
        if finding.code == Code::RelayNotRunnable && finding.card_id == root && !step {
            report.errors.push(finding);
        } else if in_scope(&finding) {
            report.warnings.push(finding);
        }
    }
    report.errors.extend(input_findings(relay, inputs));
    report.sort();
    report
}
