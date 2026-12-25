//! Render the complete, private instructions a seat reads by pointer.
use crate::StepExecution;
use ahjo_relay_model::Seat;
use std::fmt::Write;

pub(super) fn render(request: &StepExecution, seat: &Seat) -> String {
    render_for(request, seat, true)
}

/// A worker has the same context, but the lead owns the final output.
pub(super) fn render_worker(request: &StepExecution, seat: &Seat) -> String {
    let mut brief = render_for(request, seat, false);
    let _ = writeln!(
        brief,
        "You are a worker on this team. Do the work the lead gives you, save your output in the attempt directory as worker-{}.md, and report its path and findings to the lead. The lead owns the step's final output.",
        seat.id
    );
    brief
}

/// Whether `cwd` is a folder run's copy for one step
/// (`folder-attempts/<run>/<step>/work`, [`crate::run_folder::prepare`]),
/// which lands in the run's folder and is then removed (ahjo-rcbo).
fn folder_copy(cwd: &std::path::Path) -> bool {
    cwd.file_name().is_some_and(|name| name == "work")
        && cwd
            .ancestors()
            .nth(3)
            .and_then(|folder| folder.file_name())
            .is_some_and(|name| name == "folder-attempts")
}

fn render_for(request: &StepExecution, seat: &Seat, final_output: bool) -> String {
    let mut brief = String::new();
    let _ = writeln!(
        brief,
        "Run: {}\nStep: {} ({})\nSeat: {}\nAgent: {}\nHarness: {}\nWorking directory: {}\nAttempt directory: {}\n",
        request.run_id,
        request.step.title,
        request.step.id,
        seat.id,
        if seat.agent.is_empty() {
            "plain agent"
        } else {
            &seat.agent
        },
        seat.harness,
        request.cwd.display(),
        request.artifact_dir.display()
    );
    // A harness that prints only part of a long file leaves out its middle,
    // where the routed input is. This stands at the start, which it keeps
    // (ahjo-hspu).
    let _ = writeln!(
        brief,
        "Read this whole file before you start: where a tool shortens what it prints, read the part it left out.\n"
    );
    let _ = writeln!(
        brief,
        "Work in the working directory and write what you make there, unless the goal names another place. The attempt directory is Ahjo's record of this attempt, not where results go.\n"
    );
    // A repository run's attempt works in a checkout of its own, here
    // ([`crate::run_workspace::turn_path`]) or on the environment it is
    // placed on.
    let own_checkout = request.turn.is_some()
        || request
            .cwd
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with(".turn-"));
    if own_checkout {
        let _ = writeln!(
            brief,
            "The working directory is a checkout made for this attempt: go there first, wherever your session started. What you leave in it is committed to the run's branch and the checkout is then removed, so name a file by its path inside it, not by an absolute path.\n"
        );
    } else if folder_copy(&request.cwd) {
        let _ = writeln!(
            brief,
            "The working directory is a copy of the run's folder made for this step: go there first, wherever your session started. What you leave in it goes into the run's folder once the step is accepted, and the copy is then removed, so in your answer name a file by its path inside the working directory, not by an absolute path.\n"
        );
    }
    if let Some(turn) = &request.turn {
        let _ = writeln!(brief, "Starting commit: {}", turn.commit);
    }
    if let Ok(work) = ahjo_issue_ref::parse(&request.issue) {
        let _ = writeln!(brief, "Relay {}: {}", work.noun(), work.describe());
    }
    if let Some(details) = &request.step.brief {
        let _ = writeln!(brief, "Goal:\n{}\n", details.goal);
        if let Ok(work) = ahjo_issue_ref::parse(&details.issue) {
            let _ = writeln!(brief, "Brief {}: {}", work.noun(), work.describe());
        }
        for file in &details.files {
            let _ = writeln!(brief, "Reference file: {file}");
        }
        for link in &details.links {
            let _ = writeln!(brief, "Reference link: {link}");
        }
    }
    if let Some(binding) = request
        .bindings
        .bindings
        .iter()
        .find(|binding| binding.step_id == request.step.id && binding.seat_id == seat.id)
        && let Some(instructions) = binding.instructions()
        && !instructions.is_empty()
    {
        let _ = writeln!(brief, "\nAgent instructions:\n{instructions}");
    }
    for path in &request.context_paths {
        let _ = writeln!(brief, "Context path: {}", path.display());
    }
    let _ = writeln!(
        brief,
        "\nRouted input and feedback:\n{}\n",
        crate::run_inputs::unrepeat_placed(&request.input_text, &request.placed, &request.inputs)
    );
    if final_output && !request.step.outputs.is_empty() {
        brief.push_str("Return all and only these output ports in one fenced `ahjo-outputs` JSON block. Each port maps to an object with `text`; file and folder outputs must also carry an absolute `ref` path.\n");
        for port in &request.step.outputs {
            let _ = writeln!(brief, "- {} ({})", port.id, port.kind());
        }
        let example: serde_json::Map<String, serde_json::Value> = request
            .step
            .outputs
            .iter()
            .map(|port| {
                let payload = if port.kind() == ahjo_relay_model::PortKind::File
                    || port.kind() == ahjo_relay_model::PortKind::Folder
                {
                    serde_json::json!({"text":"result", "ref":"/absolute/path/to/artifact"})
                } else {
                    serde_json::json!({"text":"result"})
                };
                (port.id.clone(), payload)
            })
            .collect();
        let _ = writeln!(
            brief,
            "Example shape (replace values):\n```ahjo-outputs\n{}\n```",
            serde_json::Value::Object(example)
        );
    }
    if final_output && !request.pick_attempts.is_empty() {
        brief.push_str(&crate::run_pick::contract(
            request.judge,
            &request.pick_attempts,
            &request.pick_steps,
        ));
    } else if final_output && request.judge {
        brief.push_str("Return exactly one fenced `ahjo-verdict` block containing JSON with exactly `verdict` (pass or fail), `reason` (string), and `evidence` (array of strings).\n");
        if !request.step.outputs.is_empty() {
            brief.push_str("The `ahjo-verdict` block stands on its own: close the `ahjo-outputs` block with its ``` line first, then write the verdict block after it. Never put one block inside the other, nor a fence inside a port's text.\n");
        }
    }
    let _ = writeln!(
        brief,
        "\nWhen finished, end your last message with this line, ARTIFACT replaced by the path or port id you produced and the closing >>> kept:\n<<<AHJO-DONE run-id={} status=ok artifact=ARTIFACT>>>",
        request.run_id
    );
    brief
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BindingsSnapshot;
    use ahjo_relay_model::{Brief, Step};

    fn execution(run_work: &str, brief_work: &str) -> StepExecution {
        StepExecution {
            run_id: "run_1".into(),
            prefix: String::new(),
            keep_sessions: false,
            step: Step {
                id: "fmn_work".into(),
                title: "Work".into(),
                brief: Some(Brief {
                    goal: "Ship".into(),
                    issue: brief_work.into(),
                    ..Brief::default()
                }),
                ..Step::default()
            },
            bindings: BindingsSnapshot {
                schema: 1,
                run_id: "run_1".into(),
                relay_id: String::new(),
                relay_slug: String::new(),
                relay_rev: 0,
                input_card_id: String::new(),
                bindings: Vec::new(),
                gate_bindings: Vec::new(),
            },
            cwd: "/w".into(),
            turn: None,
            artifact_dir: "/a".into(),
            context_paths: Vec::new(),
            issue: run_work.into(),
            inputs: Vec::new(),
            input_text: String::new(),
            placed: Vec::new(),
            attempt: 1,
            judge: false,
            pick_attempts: Vec::new(),
            pick_steps: Vec::new(),
            canceled: Default::default(),
            stopping: Default::default(),
            limits: Default::default(),
        }
    }

    /// Archon's brief names the relay bead and the brief bead; Ahjo says
    /// bead or issue by tracker, with a Bead's store so bd runs in it.
    #[test]
    fn names_the_runs_work_item_and_the_briefs_own() {
        let text = render(
            &execution("bead:n1:/srv/x#x-1", "gh:a/b#2"),
            &Seat::default(),
        );
        assert!(text.contains("Relay bead: x-1 (store: /srv/x)\n"), "{text}");
        assert!(text.contains("Brief issue: a/b#2\n"), "{text}");
        let text = render(&execution("gh:a/b#2", "x-9"), &Seat::default());
        assert!(text.contains("Relay issue: a/b#2\n"), "{text}");
        assert!(text.contains("Brief bead: x-9\n"), "{text}");
        let text = render(&execution("", ""), &Seat::default());
        assert!(
            !text.contains("Relay ") && !text.contains("Brief "),
            "{text}"
        );
    }

    /// A seat with no saved agent is a plain agent, in the skill's words,
    /// and a saved agent is named by its id.
    #[test]
    fn a_seat_without_a_saved_agent_is_a_plain_agent() {
        let text = render(&execution("", ""), &Seat::default());
        assert!(text.contains("\nAgent: plain agent\n"), "{text}");
        let planner = Seat {
            agent: "planner".into(),
            ..Seat::default()
        };
        let text = render(&execution("", ""), &planner);
        assert!(text.contains("\nAgent: planner\n"), "{text}");
    }

    /// The app tells a brief's parts apart by reading it
    /// (`ahjo_relay_model::brief_parts`): what this writes around the
    /// goal and the input reads as Ahjo's frame, whatever they hold.
    #[test]
    fn the_brief_reads_back_as_frame_goal_and_input() {
        use ahjo_relay_model::{Part, Port, brief_parts};
        let mut request = execution("bead:n1:/srv/x#x-1", "");
        request.step.brief.as_mut().unwrap().goal = "Ship it.\n\nThen tell.".into();
        request.input_text = "change: Fix it.\nRouted on.".into();
        request.step.outputs = vec![Port {
            id: "port_out".into(),
            label: "Out".into(),
            ..Port::default()
        }];
        for (text, last) in [
            (render(&request, &Seat::default()), "<<<AHJO-DONE"),
            (
                render_worker(&request, &Seat::default()),
                "You are a worker",
            ),
        ] {
            let parts = brief_parts(&text);
            let kinds: Vec<Part> = parts.iter().map(|p| p.part).collect();
            assert_eq!(
                kinds,
                [Part::Frame, Part::Goal, Part::Inputs, Part::Frame],
                "{parts:#?}"
            );
            assert!(parts[0].text.contains("Relay bead: x-1"), "{parts:#?}");
            assert_eq!(parts[1].text, "Goal:\nShip it.\n\nThen tell.\n\n\n");
            assert!(parts[2].text.contains("change: Fix it.\nRouted on.\n"));
            assert!(
                parts[3].text.starts_with("Return all and only")
                    || parts[3].text.starts_with("When finished"),
                "{parts:#?}"
            );
            assert!(parts[3].text.contains(last), "{parts:#?}");
        }
    }

    /// A folder run's step works in a copy that is removed once it lands,
    /// so its brief asks for paths inside it (ahjo-rcbo: a designer's
    /// answer named files in the removed copy).
    #[test]
    fn a_folder_runs_copy_is_named_as_one_that_goes_away() {
        let mut request = execution("", "");
        let text = render(&request, &Seat::default());
        assert!(!text.contains("copy of the run's folder"), "{text}");
        request.cwd = "/n/relays/folder-attempts/run_1/ab12/work".into();
        let text = render(&request, &Seat::default());
        assert!(
            text.contains("copy of the run's folder made for this step"),
            "{text}"
        );
        assert!(
            text.contains("name a file by its path inside the working directory"),
            "{text}"
        );
    }

    /// A judge with output ports is told its verdict is a block of its own
    /// after the outputs block (ahjo-jp7d: judges nested it inside).
    #[test]
    fn a_judges_verdict_block_stands_after_its_outputs_block() {
        let mut request = execution("", "");
        request.judge = true;
        let text = render(&request, &Seat::default());
        assert!(
            text.contains("Return exactly one fenced `ahjo-verdict`"),
            "{text}"
        );
        assert!(!text.contains("stands on its own"), "{text}");
        request.step.outputs = vec![ahjo_relay_model::Port {
            id: "port_review".into(),
            ..ahjo_relay_model::Port::default()
        }];
        let text = render(&request, &Seat::default());
        let outputs = text.find("```ahjo-outputs").unwrap();
        let apart = text
            .find("The `ahjo-verdict` block stands on its own")
            .unwrap();
        assert!(outputs < apart, "{text}");
        assert!(
            text.contains("Never put one block inside the other"),
            "{text}"
        );
    }

    /// An input the goal holds by its `{name}` is not copied again into
    /// the routed input (ahjo-zxpf): the brief gives it once.
    #[test]
    fn an_input_the_goal_holds_is_given_once() {
        let mut request = execution("", "");
        request.step.brief.as_mut().unwrap().goal = "Do this: Fix the leak.".into();
        request.inputs = vec![ahjo_relay_model::RunInput {
            name: "change".into(),
            kind: "text".into(),
            value: "Fix the leak.".into(),
        }];
        request.input_text = "project: /srv/x\nchange: Fix the leak.".into();
        request.placed = vec!["change".into()];
        let text = render(&request, &Seat::default());
        assert_eq!(text.matches("Fix the leak.").count(), 1, "{text}");
        assert!(
            text.contains("project: /srv/x\nchange: see the goal above\n"),
            "{text}"
        );
    }

    #[test]
    fn a_long_brief_says_at_its_start_to_read_the_part_a_tool_left_out() {
        let mut request = execution("", "");
        request.input_text = "x".repeat(20_000);
        let brief = render(&request, &Seat::default());
        // The least a judge's tool was seen to keep of a brief's start.
        let kept = &brief[..4000];
        assert!(kept.contains("read the part it left out"), "{kept}");
    }
}
