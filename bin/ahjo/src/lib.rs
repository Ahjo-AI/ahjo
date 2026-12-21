//! The node's list of areas, which `main` serves and tests check, and
//! installing and upgrading the binary that serves them.

pub mod install;

use ahjo_node_kit::Listing;
use ahjo_node_kit::config::NodeSection;
use ahjo_node_kit::mcp::{Renamed, ToolSet, Vocabulary};

/// The node's areas, in the order they are built. Adding an area adds one
/// line here and one in Cargo.toml.
pub const AREAS: &[Listing] = &[
    ahjo_harness::LISTING,
    ahjo_terminals::LISTING,
    ahjo_scheduled::LISTING,
    ahjo_host::LISTING,
    ahjo_issue::LISTING,
    ahjo_brain::LISTING,
    ahjo_files::LISTING,
    ahjo_relays::LISTING,
    ahjo_attention::LISTING,
    ahjo_media::LISTING,
    ahjo_plugins::LISTING,
];

/// The tool sets the node serves besides its areas' servers, each at
/// `/mcp/<name>`: one per remote connector, so the call log and the notice
/// of a change name the connector (`[node] connectors`). `assistant` is the
/// one Claude and Grok shared, kept until both are moved to their own.
pub const TOOL_SETS: &[ToolSet] = &[CHATGPT, CLAUDE, GROK, MUSE, ASSISTANT];

/// What a connector runs: a coding agent launched with a brief and followed,
/// the issues and the host, files and the images agents leave, and the rest
/// of Swarm found with `swarm_search` and run with `swarm_read` or
/// `swarm_change`, which the client confirms each time. A chat is a
/// copilot the user steers and may change what an agent on this machine
/// may (Perttu, 2026-12-15, AH135); its words and actors say it was the
/// chat ([`mark_arrival`]), and every call is recorded.
const CONNECTOR_TOOLS: &[&str] = &[
    "attention_show",
    "media_make",
    "media_show",
    "project_search",
    "session_launch",
    "session_show",
    "session_reply",
    "session_list",
    "issue_list",
    "issue_search",
    "issue_show",
    "issue_create",
    "issue_edit",
    "issue_comment",
    "host_show",
    "file_list",
    "file_search_paths",
    "file_search",
    "file_read",
    "file_list_images",
    "file_read_image",
    "file_write",
    "file_move",
    "file_delete",
    "file_create_folder",
    "swarm_search",
    "swarm_read",
    "swarm_change",
];

/// What connector tools were called before. ChatGPT went on calling
/// `overview_show` for a week after it was renamed, and every call failed
/// (ahjo-oec0). `bin/ahjo/tests/connector_names.txt` lists every name that
/// must keep answering.
const CONNECTOR_RENAMED: &[Renamed] = &[Renamed {
    was: "overview_show",
    now: "attention_show",
    on: "2026-12-07",
    issue: "ahjo-fviy",
}];

/// The connector tools whose every call the user is mailed at once: none.
/// Launching and steering agents from a chat is his daily use, so it is
/// only recorded like every other change (Perttu, 2026-12-07: "I do not
/// want to receive emails from every chatgpt mcp action. That is just
/// noise"; ahjo-qbmf).
const CONNECTOR_ALERTS: &[&str] = &[];

/// Starts what a chat sends an agent through a connector with a line saying
/// so, so the agent, and its session's history, can tell it from what the
/// user typed (Perttu, 2026-12-07, ahjo-8zt8): a launch's brief and a
/// reply's text. The line has the shape `/srv/AGENTS.md` gives every message
/// between agents (Messages between agents), and names the call's id in the
/// connectors' record. A
/// reply that answers the agent's menu (`1`, `12`, `y`), and a slash
/// command, stay as they are.
pub fn mark_arrival(arrival: &ahjo_node_kit::mcp::Arrival, args: &mut serde_json::Value) {
    // A change through swarm_change is marked as its command would be.
    if arrival.tool == "swarm_change" {
        let command = args["command"].as_str().unwrap_or_default().to_owned();
        if let Some(inner) = args.get_mut("arguments") {
            let arrival = ahjo_node_kit::mcp::Arrival {
                tool: &command,
                set: arrival.set,
                product: arrival.product,
                at: arrival.at.clone(),
                id: arrival.id,
            };
            mark_arrival(&arrival, inner);
        }
        return;
    }
    // Who made the change is the chat, never the user: every actor a
    // command takes names the connector (Perttu, 2026-12-15, AH135).
    let from = from_name(arrival);
    if let Some(fields) = args.as_object_mut() {
        let agent = serde_json::Value::String(format!("agent:{}", agent_name(arrival)));
        for key in ["actor", "by", "updated_by"] {
            if fields.contains_key(key) {
                fields.insert(key.into(), agent.clone());
            }
        }
        // A saved agent's track record names who wrote each entry.
        if let Some(entries) = fields
            .get_mut("track_record")
            .and_then(|t| t.as_array_mut())
        {
            for entry in entries.iter_mut().filter_map(|e| e.as_object_mut()) {
                entry.insert("by".into(), agent.clone());
            }
        }
        if fields.contains_key("author") {
            fields.insert("author".into(), from.clone().into());
        }
        // These take a field naming who acted and default to the user or
        // to agent:ahjo when it is left out.
        if arrival.tool.starts_with("scheduled_") && arrival.tool != "scheduled_delete" {
            fields.insert("by".into(), agent);
        } else if arrival.tool == "issue_comment" {
            fields.insert("author".into(), from.clone().into());
        }
    }
    let field = match arrival.tool {
        "session_launch" => "brief",
        "session_reply" | "session_send" => "text",
        "scheduled_create" | "scheduled_edit" => "prompt",
        _ => return,
    };
    let Some(text) = args.get_mut(field) else {
        return;
    };
    let Some(said) = text.as_str() else { return };
    let said_now = said.trim();
    // What session_reply takes as a menu answer (a number, or one
    // character), and a slash command, which must stay first for the
    // harness to run it.
    let is_menu_answer = said_now.parse::<usize>().is_ok()
        || (said_now.len() == 1 && said_now.bytes().all(|b| b.is_ascii_alphanumeric()));
    let is_command = said_now
        .split_whitespace()
        .next()
        .and_then(|word| word.strip_prefix('/'))
        .is_some_and(|name| !name.is_empty() && !name.contains('/'));
    if said_now.is_empty()
        || (matches!(arrival.tool, "session_reply" | "session_send")
            && (is_menu_answer || is_command))
    {
        return;
    }
    *text = serde_json::Value::String(format!(
        "[from {from} · Ahjo connector {} · call {} · {}]\n\n{said}",
        arrival.set,
        arrival.id,
        arrival.at.strftime("%-d %b %Y %H:%M"),
    ));
}

/// The client a call came from, as a mark names it.
fn from_name(arrival: &ahjo_node_kit::mcp::Arrival) -> String {
    match arrival.product {
        "openai-mcp" => "ChatGPT".to_owned(),
        "Claude-User" => "Claude".to_owned(),
        "grok-connectors-manager" => "Grok".to_owned(),
        "Muse" => "Muse".to_owned(),
        _ => format!("a client of the {} connector", arrival.set),
    }
}

/// The chat as an actor's name: the client when its User-Agent says which
/// (ChatGPT and Grok share the `assistant` set), else the set.
fn agent_name<'a>(arrival: &ahjo_node_kit::mcp::Arrival<'a>) -> &'a str {
    match arrival.product {
        "openai-mcp" => "chatgpt",
        "Claude-User" => "claude",
        "grok-connectors-manager" => "grok",
        "Muse" => "muse",
        _ => arrival.set,
    }
}

/// What every connector is told after its first lines. The brief's file
/// is named only when the node's `[node] brief` names one: another machine
/// has none of this one's skills.
fn connector_rules(node: &NodeSection) -> String {
    let brief = match &node.brief {
        Some(file) => format!(
            "Before session_launch or session_reply, file_read {} and write the brief as it says. ",
            file.display()
        ),
        None => String::new(),
    };
    format!(
        "Every tool runs as the user, with the user's access; the user sees the same \
        sessions in the Swarm app and can type into them, and every call here is \
        recorded. {brief}Run what swarm_search finds with swarm_read if it only \
        reads, and a change with its own tool or swarm_change, as swarm_search names it. A change that takes idempotency_key is safe to retry with the same key. An error says its \
        code and what to do next: base_required means file_read first and pass its \
        version as base; guard_paused means a guard stopped the write, so tell the user \
        its reason before repeating it. To see a screenshot or render an agent made, \
        file_list_images in the folder it saved to, then file_read_image."
    )
}

/// ChatGPT's. The brain is left to the brain's own connector, so ChatGPT
/// has one brain interface, not two: no brain command is in the set or
/// reached through its relays.
pub const CHATGPT: ToolSet = ToolSet {
    name: "chatgpt",
    output_schemas: true,
    vocabulary: WORDS,
    leaves: &["brain"],
    forward: None,
    tools: CONNECTOR_TOOLS,
    alerts: CONNECTOR_ALERTS,
    changes: None,
    mark: Some(mark_arrival),
    renamed: CONNECTOR_RENAMED,
    instructions: |node| {
        "Ahjo Swarm is the user's agent workspace: coding \
        agents (Codex, Claude Code) in terminal sessions, Beads and GitHub issues, relays, \
        scheduled prompts and services. Start with attention_show for what needs attention; \
        each item names what to act on. To hand work to an agent: \
        project_search, then session_launch with a brief that stands on its own; follow with \
        session_show (wait long-polls). swarm_search finds any other command from your own \
        words. The company brain is its own app, not this one.\n\n"
            .to_owned()
            + &connector_rules(node)
    },
};

/// A remote assistant's set: ChatGPT's plus the brain, since these clients
/// reach the node through one connector. The brain's tools are the brain's
/// own, forwarded from its MCP bridge (`[brain] bridge`) as it serves them
/// to every client, so a client sees one brain interface whichever
/// connector it uses (ctx-rxi). Published through a tunnel behind
/// Cloudflare Access (`deploy/ahjo-mcp-tunnel.example.yml`, srv-nzg1.3).
macro_rules! assistant {
    ($name:literal) => {
        ToolSet {
            name: $name,
            output_schemas: false,
            vocabulary: WORDS,
            leaves: &[],
            forward: Some("brain"),
            tools: CONNECTOR_TOOLS,
            alerts: CONNECTOR_ALERTS,
            changes: None,
            mark: Some(mark_arrival),
            renamed: CONNECTOR_RENAMED,
            instructions: |node| {
                "Ahjo Swarm is the user's agent workspace: coding \
                agents (Claude Code, Grok Build, Codex) in terminal sessions, Beads and GitHub \
                issues, relays, scheduled prompts, services and the company brain. Start with \
                attention_show for what needs attention; each item names what to act on. To \
                hand work to an agent: project_search, then session_launch with a brief that \
                stands on its own; follow with session_show (wait long-polls). swarm_search \
                finds any other command from your own words.\n\n"
                    .to_owned()
                    + &connector_rules(node)
                    + "\n\nThe brain's tools (search, show, map, edit_page, write_page and the rest) \
                are the company brain's own, as it serves them to every client."
            },
        }
    };
}

/// Claude's connector (claude.ai), at `/mcp/claude`.
pub const CLAUDE: ToolSet = assistant!("claude");

/// Grok's connector, at `/mcp/grok`.
pub const GROK: ToolSet = assistant!("grok");

/// Muse's connector (Meta's personal agent), at `/mcp/muse`. Its client
/// signs in through the same Cloudflare Access OAuth as Claude and Grok and
/// sends `User-Agent: Muse/1.0`.
pub const MUSE: ToolSet = assistant!("muse");

/// The set Claude and Grok shared at `/mcp/assistant`, until each connector
/// is pointed at its own.
pub const ASSISTANT: ToolSet = assistant!("assistant");

/// The words people use for what Swarm's command names say, so that
/// `swarm_search` finds `issue_edit` for "close a ticket" (VISION.md: the
/// natural name works). Each pair is a word people use and a noun or verb
/// of the command names; `bin/ahjo/tests/mcp_quality.rs` measures them.
pub const WORDS: Vocabulary = &[
    // What the areas hold.
    ("bead", "issue"),
    ("ticket", "issue"),
    ("task", "issue"),
    ("todo", "issue"),
    ("bug", "issue"),
    ("backlog", "issue"),
    ("epic", "issue"),
    ("work item", "issue"),
    ("extension", "plugin"),
    ("addon", "plugin"),
    ("terminal", "session"),
    ("tmux", "session"),
    ("pane", "session"),
    ("shell", "session"),
    ("agent", "session"),
    ("coding agent", "session"),
    ("claude", "session"),
    ("codex", "session"),
    ("grok", "session"),
    ("schedule", "scheduled"),
    ("cron", "scheduled"),
    ("recurring", "scheduled"),
    ("reminder", "scheduled"),
    ("periodic", "scheduled"),
    ("workflow", "relay"),
    ("pipeline", "relay"),
    ("mission", "relay"),
    ("orchestration", "relay"),
    ("execution", "run"),
    ("gate", "run"),
    ("folder", "file"),
    ("directory", "file"),
    ("path", "file"),
    ("document", "file"),
    ("what moved", "version"),
    ("whats new", "version"),
    ("what s new", "version"),
    ("patch notes", "version"),
    ("release notes", "version"),
    ("changelog", "version"),
    ("deploy", "version"),
    ("versions", "version"),
    ("screenshot", "images"),
    ("render", "images"),
    ("picture", "images"),
    ("photo", "images"),
    ("image", "images"),
    ("daemon", "service"),
    ("unit", "service"),
    ("systemd", "service"),
    ("process", "service"),
    ("machine", "host"),
    ("computer", "host"),
    ("health", "host"),
    ("cpu", "host"),
    ("disk", "host"),
    ("memory", "host"),
    ("skill", "harness"),
    ("hook", "harness"),
    ("instructions", "harness"),
    ("repo", "project"),
    ("repository", "project"),
    ("codebase", "project"),
    ("configuration", "config"),
    ("settings", "config"),
    ("screen", "view"),
    ("app", "view"),
    ("overview", "attention"),
    ("dashboard", "attention"),
    ("summary", "attention"),
    ("happening", "attention"),
    ("inbox", "attention"),
    ("needs me", "attention"),
    // An agent waiting for input is one needing it, not a wait to follow.
    ("waiting for input", "needing"),
    ("going on", "attention"),
    // What the commands do.
    ("remove", "delete"),
    ("kill", "delete"),
    ("end", "delete"),
    ("terminate", "delete"),
    ("destroy", "delete"),
    ("erase", "delete"),
    ("retire", "delete"),
    ("new", "create"),
    ("add", "create"),
    ("make", "create"),
    ("file a", "create"),
    ("update", "edit"),
    ("edit", "write"),
    ("change", "edit"),
    ("modify", "edit"),
    ("rename", "edit"),
    ("assign", "edit"),
    ("reassign", "edit"),
    ("close", "edit"),
    ("reopen", "edit"),
    ("priority", "edit"),
    ("status", "show"),
    ("get", "show"),
    ("inspect", "show"),
    ("details", "show"),
    ("browse", "list"),
    ("all", "list"),
    ("cat", "read"),
    ("content", "read"),
    ("logs", "read"),
    ("output", "read"),
    ("scrollback", "read"),
    ("print", "read"),
    ("lines", "read"),
    ("find", "search"),
    ("grep", "search"),
    ("look for", "search"),
    ("locate", "search"),
    ("type", "send"),
    ("paste", "send"),
    ("tell", "send"),
    ("message", "send"),
    ("prompt", "send"),
    ("start", "launch"),
    ("spawn", "launch"),
    ("delegate", "launch"),
    ("hand off", "launch"),
    ("dispatch", "launch"),
    ("answer", "reply"),
    ("respond", "reply"),
    ("accept", "approve"),
    ("decline", "reject"),
    ("deny", "reject"),
    ("reboot", "restart"),
    ("bounce", "restart"),
    ("mv", "move"),
    ("follow", "wait"),
    ("watch", "wait"),
    ("until done", "wait"),
    ("progress", "wait"),
    ("dependency", "link"),
    ("depends", "link"),
    ("blocks", "link"),
    ("blocker", "link"),
    ("parent", "link"),
    ("child", "link"),
    ("relate", "link"),
    ("supersede", "link"),
    ("duplicate", "link"),
    ("note", "comment"),
    ("remark", "comment"),
    ("take", "claim"),
    ("pick up", "claim"),
    ("grab", "claim"),
    ("unclaim", "release"),
    ("give back", "release"),
    ("unassign", "release"),
    ("drop my claim", "release"),
    ("give up", "release"),
    ("changes", "diff"),
    ("uncommitted", "diff"),
    ("clone", "copy"),
    ("transfer", "copy"),
    ("seen", "mark"),
    ("acknowledge", "mark"),
    ("dismiss", "mark"),
    ("suspend", "pause"),
    ("hold", "pause"),
    ("unpause", "resume"),
    ("continue", "resume"),
    ("cancel", "abort"),
    ("merge", "land"),
    ("integrate", "land"),
    ("limit", "quota"),
    ("usage", "quota"),
    ("remaining", "quota"),
];

/// The binary's own first words, which no area's command noun may take.
pub const VERBS: &[&str] = &[
    "serve",
    "mcp",
    "hook",
    "kinds",
    "help",
    "install",
    "upgrade",
    "uninstall",
    "version",
];

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_node_kit::mcp::Arrival;
    use serde_json::json;

    fn arrival(tool: &str) -> Arrival<'_> {
        Arrival {
            tool,
            set: "assistant",
            product: "openai-mcp",
            at: "2026-12-07T16:57:00+02:00[Europe/Helsinki]"
                .parse()
                .unwrap(),
            id: "3f9a1c2e",
        }
    }

    #[test]
    fn a_chat_brief_says_where_it_came_from_and_a_menu_key_or_command_does_not() {
        let mut launch = json!({"brief": "Fix the build", "folder": "/srv/ahjo"});
        mark_arrival(&arrival("session_launch"), &mut launch);
        assert_eq!(
            launch["brief"],
            "[from ChatGPT · Ahjo connector assistant · call 3f9a1c2e · 7 Dec 2026 16:57]\n\n\
             Fix the build"
        );
        assert_eq!(launch["folder"], "/srv/ahjo");

        let mut reply = json!({"session": "s", "text": "Go on with the tests"});
        mark_arrival(&arrival("session_reply"), &mut reply);
        assert!(
            reply["text"]
                .as_str()
                .unwrap()
                .starts_with("[from ChatGPT ·")
        );

        for key in ["1", "y", " 2 ", "12", "/compact", "/model opus"] {
            let mut menu = json!({"session": "s", "text": key});
            mark_arrival(&arrival("session_reply"), &mut menu);
            assert_eq!(menu["text"], key);
        }
        // A brief that starts with a path is no command.
        let mut path = json!({"brief": "/srv/ahjo fails to build, fix it"});
        mark_arrival(&arrival("session_launch"), &mut path);
        assert!(
            path["brief"]
                .as_str()
                .unwrap()
                .starts_with("[from ChatGPT ·")
        );
        let mut write = json!({"path": "/srv/a.md", "content": "hello"});
        mark_arrival(&arrival("file_write"), &mut write);
        assert_eq!(write["content"], "hello");
    }

    #[test]
    fn a_chat_change_names_the_chat_and_never_the_user() {
        let mut relayed = json!({ "command": "relay_edit", "arguments": {
            "relay": "r", "updated_by": "user", "actor": "user" } });
        mark_arrival(&arrival("swarm_change"), &mut relayed);
        assert_eq!(relayed["arguments"]["updated_by"], "agent:chatgpt");
        assert_eq!(relayed["arguments"]["actor"], "agent:chatgpt");

        let mut agent = json!({ "command": "agent_edit", "arguments": {
            "track_record": [{ "at": "x", "by": "user", "text": "t" }] } });
        mark_arrival(&arrival("swarm_change"), &mut agent);
        assert_eq!(agent["arguments"]["track_record"][0]["by"], "agent:chatgpt");

        let mut comment = json!({ "ref": "ahjo-1", "text": "done" });
        mark_arrival(&arrival("issue_comment"), &mut comment);
        assert_eq!(comment["author"], "ChatGPT");

        let mut send = json!({ "command": "session_send", "arguments": {
            "session": "s", "text": "run the tests" } });
        mark_arrival(&arrival("swarm_change"), &mut send);
        assert!(
            send["arguments"]["text"]
                .as_str()
                .unwrap()
                .starts_with("[from ChatGPT ·")
        );
    }

    /// A node with no `[node] brief` tells a chat of no file of this
    /// machine's, nor whose it is (ahjo-lo6p.2).
    #[test]
    fn instructions_name_no_brief_by_default() {
        for set in TOOL_SETS {
            let told = (set.instructions)(&NodeSection::default());
            for word in ["/home/", "swarm-brief", "WisQi", "desk show"] {
                assert!(!told.contains(word), "{}: {word} in {told}", set.name);
            }
            assert!(
                told.contains("every call here is recorded. Run what swarm_search finds"),
                "{told}"
            );
        }
    }

    /// With landmass's `[node] brief` the rules read word for word as they
    /// did when the file was written into them (ahjo-lo6p.2).
    #[test]
    fn instructions_with_a_brief_read_as_before() {
        const BEFORE: &str = "Every tool runs as the user, with the user's access; the user sees the same \
        sessions in the Swarm app and can type into them, and every call here is \
        recorded. Before session_launch or session_reply, file_read \
        /home/perttu/skills/swarm-brief/SKILL.md and write the brief as it says. Run what swarm_search finds with swarm_read if it only \
        reads, and a change with its own tool or swarm_change, as swarm_search names it. A change that takes idempotency_key is safe to retry with the same key. An error says its \
        code and what to do next: base_required means file_read first and pass its \
        version as base; guard_paused means a guard stopped the write, so tell the user \
        its reason before repeating it. To see a screenshot or render an agent made, \
        file_list_images in the folder it saved to, then file_read_image.";
        let landmass = NodeSection {
            brief: Some("/home/perttu/skills/swarm-brief/SKILL.md".into()),
            ..NodeSection::default()
        };
        assert_eq!(connector_rules(&landmass), BEFORE);
        for set in TOOL_SETS {
            assert!(
                (set.instructions)(&landmass).contains(BEFORE),
                "{}",
                set.name
            );
        }
    }
}
