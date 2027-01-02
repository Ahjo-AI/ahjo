//! The node's list of areas, which `main` serves and tests check, and
//! installing and upgrading the binary that serves them.

pub mod install;

use ahjo_node_kit::Listing;
use ahjo_node_kit::config::NodeSection;
use ahjo_node_kit::mcp::{Client, Forward, Reads, Renamed, ToolSet, Vocabulary, chat_name};

/// The node's areas, in the order they are built. Adding an area adds one
/// line here and one in Cargo.toml.
pub const AREAS: &[Listing] = &[
    ahjo_harness::LISTING,
    ahjo_terminals::LISTING,
    ahjo_scheduled::LISTING,
    ahjo_host::LISTING,
    ahjo_issue::LISTING,
    ahjo_brain::LISTING,
    ahjo_desk::LISTING,
    ahjo_files::LISTING,
    ahjo_relays::LISTING,
    ahjo_attention::LISTING,
    ahjo_media::LISTING,
    ahjo_plugins::LISTING,
];

/// The tool sets the node serves besides its areas' servers, each at
/// `/mcp/<name>`, for the remote connectors (`[node] connectors`).
pub const TOOL_SETS: &[ToolSet] = &[MUSE, ASSISTANT];

/// What a connector lists of Swarm: what needs attention, agents launched
/// with a brief and followed, issues and files read, and the three that find
/// and run the rest. A chat reads its whole list before the first word, so
/// the list stays short (ahjo-k1dq.6); `mcp_quality.rs` measures it. Whether
/// the client asks the user before a change is up to the client. A chat is a
/// copilot the user steers and may change what an agent on this machine may
/// (Perttu, 2026-12-15, AH135); its words and actors say it was the chat
/// ([`mark_arrival`]), and every call is recorded.
const CONNECTOR_TOOLS: &[&str] = &[
    "attention_show",
    "command_search",
    "command_read",
    "command_change",
    "issue_search",
    "issue_show",
    "session_list",
    "session_show",
    "session_reply",
    "session_launch",
    "file_read",
    "file_list",
];

/// What a connector listed until 2026-12-23. A chat goes on calling what it
/// loaded then, so each answers still (ahjo-34mf takes them out).
const CONNECTOR_UNLISTED: &[&str] = &[
    "media_make",
    "media_show",
    "project_search",
    "issue_list",
    "issue_create",
    "issue_edit",
    "issue_comment",
    "host_show",
    "file_search_paths",
    "file_search",
    "file_list_images",
    "file_read_image",
    "file_write",
    "file_move",
    "file_delete",
    "file_create_folder",
];

/// The brain's tools a connector lists, by the names its bridge gives them.
const BRAIN_TOOLS: &[&str] = &["search", "show", "ask_context"];

/// The areas whose own servers a connector forwards. The Desk's tools are
/// all found by search, as the brain's others are, so that the list stays as
/// short as it is (ahjo-ljqb.2).
const FORWARDED: &[Forward] = &[
    Forward {
        area: "brain",
        lists: Some(BRAIN_TOOLS),
    },
    Forward {
        area: "desk",
        lists: Some(&[]),
    },
];

/// What connector tools were called before. ChatGPT went on calling
/// `overview_show` for a week after it was renamed, and every call failed
/// (ahjo-oec0). `bin/ahjo/tests/connector_names.txt` lists every name that
/// must keep answering.
const CONNECTOR_RENAMED: &[Renamed] = &[
    Renamed {
        was: "overview_show",
        now: "attention_show",
        on: "2026-12-07",
        issue: "ahjo-fviy",
    },
    now_command("swarm_search", "command_search"),
    now_command("swarm_read", "command_read"),
    now_command("swarm_change", "command_change"),
];

/// The three tools that reach the rest find and run the brain's tools too,
/// so they no longer have Swarm's name.
const fn now_command(was: &'static str, now: &'static str) -> Renamed {
    Renamed {
        was,
        now,
        on: "2026-12-23",
        issue: "ahjo-k1dq.5",
    }
}

/// The connectors' clients. ChatGPT's tool wrapper reads
/// `structuredContent` (ahjo-x52), and so does the script that makes
/// Muse's calls (ahjo-k1dq.2); Grok acts on what comes as text alone, as every
/// error does (ahjo-kxfr). What Claude reads has not been seen.
const CLIENTS: &[Client] = &[
    client("openai-mcp", "ChatGPT", Some(Reads::Structured)),
    client("grok-connectors-manager", "Grok", Some(Reads::Text)),
    client("Claude-User", "Claude", None),
    client("Muse", "Muse", Some(Reads::Structured)),
];

const fn client(product: &'static str, name: &'static str, reads: Option<Reads>) -> Client {
    Client {
        product,
        name,
        reads,
    }
}

/// Starts what a chat sends an agent through a connector with a line saying
/// so, so the agent, and its session's history, can tell it from what the
/// user typed (Perttu, 2026-12-07, ahjo-8zt8): a launch's brief and a
/// reply's text. The line has the shape `/srv/AGENTS.md` gives every message
/// between agents (Messages between agents), and names the call's id in the
/// connectors' record. A
/// reply that answers the agent's menu (`1`, `12`, `y`), and a slash
/// command, stay as they are.
pub fn mark_arrival(arrival: &ahjo_node_kit::mcp::Arrival, args: &mut serde_json::Value) {
    // A change through command_change is marked as its command would be.
    if arrival.tool == "command_change" {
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
    chat_name(CLIENTS, arrival.product, arrival.set)
}

/// The chat as an actor's name: the client when its User-Agent says which
/// (ChatGPT and Grok share the `assistant` set), else the set.
fn agent_name(arrival: &ahjo_node_kit::mcp::Arrival) -> String {
    match CLIENTS.iter().find(|c| c.product == arrival.product) {
        Some(client) => client.name.to_lowercase(),
        None => arrival.set.to_owned(),
    }
}

/// What every connector is told after its first lines. Another file with more
/// on writing a brief is named only when the node's `[node] brief` names one:
/// another machine has none of this one's skills.
fn connector_rules(node: &NodeSection) -> String {
    let brief = match &node.brief {
        Some(file) => format!(" {} says more on briefs.", file.display()),
        None => String::new(),
    };
    format!(
        "Hand work to an agent only when the user asks for it. First look for a session or \
        issue that already has it. If one does, send it there with session_reply, or \
        issue_comment through command_change. Else session_launch in the project's folder. \
        The agent is usually a stronger model than you, and has not seen this chat. Write \
        to it as to a colleague you respect: relaxed, in whole sentences, with no headings \
        or list of steps. Tell it what the user wants in the end and why, what they \
        decided, in their own words, and what they only wondered about, what you know and \
        where from, and what you are unsure of. Ask what it thinks, and leave it room to \
        question the idea and find its own way. Add no conditions or approvals that the \
        user did not ask for.{brief} Then check with session_show that it has taken the \
        brief. Put anything more in one message and wait for its answer (wait long-polls).\n\n\
        command_search finds every command not listed here, such as project_search, issue_edit \
        and file_write, and tools to write and edit Brain pages: run one that only reads with \
        command_read, and a change with command_change. On the Desk, where agents ask the user \
        to decide, ask_list gives what waits for the user and ask_show one ask, both with \
        command_read. A change that takes idempotency_key is safe to retry with the same key. An \
        error says its code and what to do next: base_required means file_read first and pass \
        its version as base; guard_paused means a guard stopped the write, so tell the user its \
        reason before repeating it. To see a screenshot or render an agent made, run \
        file_list_images on the folder it saved to, then file_read_image, both with \
        command_read.\n\n\
        Every tool runs as the user, with the user's access; the user sees the same sessions in \
        the Swarm app and can type into them, and every call here is recorded."
    )
}

/// A remote assistant's set: Swarm's tools and the brain's, since a client
/// reaches the node through one connector. The brain's tools are the brain's
/// own, forwarded from its MCP bridge (`[brain] bridge`) as it serves them
/// to every client, so a client sees one brain interface whichever
/// connector it uses (ctx-rxi). Published through a tunnel behind
/// Cloudflare Access (`deploy/ahjo-mcp-tunnel.example.yml`, srv-nzg1.3).
macro_rules! assistant {
    ($name:literal) => {
        ToolSet {
            name: $name,
            vocabulary: WORDS,
            forward: FORWARDED,
            tools: CONNECTOR_TOOLS,
            unlisted: CONNECTOR_UNLISTED,
            mark: Some(mark_arrival),
            renamed: CONNECTOR_RENAMED,
            clients: CLIENTS,
            instructions: |node| {
                "Ahjo Swarm is the user's workspace for agents, issues, files, relays and services. \
                To catch up, or to see what needs the user, start with attention_show. To look \
                something up, start with brain_search for knowledge and decisions, issue_search \
                for work, and file_read for a file you can name.\n\n"
                    .to_owned()
                    + &connector_rules(node)
                    + "\n\nFor the Brain inbox, \
                use brain_propose_context for a lasting note or brain_ingest_source for a whole \
                text document. Give the source and flag unchecked claims. Keep secrets out. \
                For temporary files, use a fresh folder under ~/tmp/ if home is served. \
                Use file_create_folder for each missing folder before file_write. Share the path."
            },
        }
    };
}

/// Muse's connector (Meta's personal agent), at `/mcp/muse`. Its client
/// signs in through the same Cloudflare Access OAuth as ChatGPT and Grok and
/// sends `User-Agent: Muse/1.0`.
pub const MUSE: ToolSet = assistant!("muse");

/// ChatGPT's and Grok's connector, at `/mcp/assistant`. What a chat did
/// names the client by its User-Agent ([`mark_arrival`]), so one set serves
/// both; sets of their own went unused and were removed (ahjo-bb55).
pub const ASSISTANT: ToolSet = assistant!("assistant");

/// The words people use for what Swarm's command names say, so that
/// `command_search` finds `issue_edit` for "close a ticket" (VISION.md: the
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
    // Not a question alone: agents ask those in their sessions too.
    ("open question", "desk"),
    ("open questions", "desk"),
    ("decision", "desk"),
    ("completion notice", "desk"),
    ("waiting for me", "desk"),
    ("waiting on me", "desk"),
    ("waiting for the user", "desk"),
    ("waiting on the user", "desk"),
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
    // An issue is closed by editing it, a session by ending it.
    ("close", "issue_edit"),
    ("close", "session_delete"),
    ("stop", "session_delete"),
    ("save", "write"),
    ("save", "brain_propose_context"),
    ("save", "brain_ingest_source"),
    ("make a picture", "media_make"),
    ("make an image", "media_make"),
    ("generate", "media_make"),
    ("draw", "media_make"),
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

/// The binary's own verbs below a noun of the node's: they ask no node, so
/// no command of an area may have the name.
pub const HOST_VERBS: &[&str] = &[
    "host run",
    "host change",
    "host room",
    "host reserve",
    "host create",
    "host close",
    "host repair",
];

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_node_kit::mcp::Arrival;
    use serde_json::json;

    #[test]
    fn a_change_is_signed_with_a_name_that_is_known_as_a_chats() {
        for client in CLIENTS {
            assert!(
                ahjo_node_kit::mcp::is_chat_name(client.name),
                "{}",
                client.name
            );
        }
        let nameless = chat_name(CLIENTS, "curl", "assistant");
        assert!(ahjo_node_kit::mcp::is_chat_name(&nameless));
    }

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
        mark_arrival(&arrival("command_change"), &mut relayed);
        assert_eq!(relayed["arguments"]["updated_by"], "agent:chatgpt");
        assert_eq!(relayed["arguments"]["actor"], "agent:chatgpt");

        let mut agent = json!({ "command": "agent_edit", "arguments": {
            "track_record": [{ "at": "x", "by": "user", "text": "t" }] } });
        mark_arrival(&arrival("command_change"), &mut agent);
        assert_eq!(agent["arguments"]["track_record"][0]["by"], "agent:chatgpt");

        let mut comment = json!({ "ref": "ahjo-1", "text": "done" });
        mark_arrival(&arrival("issue_comment"), &mut comment);
        assert_eq!(comment["author"], "ChatGPT");

        let mut send = json!({ "command": "session_send", "arguments": {
            "session": "s", "text": "run the tests" } });
        mark_arrival(&arrival("command_change"), &mut send);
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
                told.contains("that the user did not ask for. Then check"),
                "{told}"
            );
        }
    }

    /// Both connector sets must teach the same handoff even with a
    /// configured brief (ahjo-lo6p.2, AH182, AH290).
    #[test]
    fn connectors_explain_where_to_send_work_and_files() {
        let landmass = NodeSection {
            brief: Some("/home/perttu/skills/swarm-brief/SKILL.md".into()),
            ..NodeSection::default()
        };
        for set in TOOL_SETS {
            let told = (set.instructions)(&landmass);
            for instruction in [
                "/home/perttu/skills/swarm-brief/SKILL.md says more on briefs",
                "check with session_show that it has taken the brief",
                "start with attention_show",
                "start with brain_search",
                "ask_list",
                "ask_show",
                "brain_propose_context",
                "brain_ingest_source",
                "~/tmp/",
                "file_create_folder",
                "file_write",
            ] {
                assert!(told.contains(instruction), "{}: {instruction}", set.name);
            }
        }
    }
}
