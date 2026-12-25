//! Every tool call, without recording input or error details.

use super::rpc::Caller;

pub(super) fn record(server: &str, caller: &Caller, tool: &str, target: &str, outcome: &str) {
    eprintln!("{server}: {}", line(caller, tool, target, outcome));
}

/// A command a tool set's `command_read` or `command_change` ran, beside the
/// line that tool's own call makes.
pub(super) fn relayed(through: &str, tool: &str, target: &str, outcome: &str) {
    eprintln!("ahjo: mcp {through} ran {tool} target={target:?} {outcome}");
}

fn line(caller: &Caller, tool: &str, target: &str, outcome: &str) -> String {
    let mut line = format!(
        "{} {:?} {tool} target={:?} {outcome}",
        caller.transport, caller.who, target
    );
    if caller.connector {
        line.push_str(" door=connectors");
    }
    if let Some(set) = &caller.set {
        line.push_str(&format!(" set={set}"));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logs_only_safe_fields() {
        let mut caller = Caller {
            who: "client".into(),
            transport: "mcp",
            set: None,
            connector: false,
            is_test: false,
            context: None,
            kept: Default::default(),
        };
        assert_eq!(
            line(&caller, "session_send", "node-a", "failed"),
            "mcp \"client\" session_send target=\"node-a\" failed"
        );
        caller.set = Some("grok".into());
        caller.connector = true;
        assert_eq!(
            line(&caller, "session_send", "node-a", "ok"),
            "mcp \"client\" session_send target=\"node-a\" ok door=connectors set=grok"
        );
    }
}
