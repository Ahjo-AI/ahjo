//! The MCP quality gate: what an agent pays and gets from Ahjo's MCP,
//! measured on the whole binary against `mcp_quality.json`.
//!
//! - Context: each tool set's tool count, the bytes of its tool list and
//!   instructions, and a token estimate, with the brain's tools that the set
//!   forwards, as a client loads them all. Growth past the baseline's slack
//!   fails until the baseline is rewritten on purpose, and so does a set over
//!   `MOST_TOKENS`. The brain is Ahjo Brain's own server over a made-up
//!   brain, so a listed tool that grows there fails here.
//! - Each listed tool, the brain's too: a description of at most `LONG`
//!   characters, a schema without nulls and defaults that say nothing, and an
//!   idempotency key on a change. What a set does not list, its search finds.
//! - Discovery: `command_search` on everyday intents, in words that are not
//!   the commands' (`QUERIES`; the held-out half was never tuned on). Its
//!   recall and precision may not fall below the baseline.
//! - Answers: what a chat gets by default of the commands it reads most, on
//!   a busy node, in bytes (`answers`).
//! - Both protocol eras on one endpoint, and a retry with an idempotency
//!   key that does not run twice.
//!
//! `AHJO_MCP_BASELINE=write` rewrites the baseline with what was measured;
//! commit it with the reason. Each run writes its measurements as JSON to
//! `mcp_quality.measured.json` in Cargo's test temp folder, to compare
//! releases.

#![cfg(unix)]

use std::net::SocketAddr;
use std::process::Command;

use ahjo_node_kit::product::{self, Instance};
use ahjo_testkit::{process::Node, tmux::Server};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

mod answers;

/// An intent in an agent's words, and the commands that answer it.
type Query = (&'static str, &'static [&'static str]);

/// Intents the vocabulary was tuned on.
const TUNED: &[Query] = &[
    ("restart the daemon", &["service_restart"]),
    ("kill terminal", &["session_delete"]),
    ("end the agent session", &["session_delete"]),
    (
        "workflow pipeline status",
        &["relay_show", "run_show", "run_list", "relay_list"],
    ),
    (
        "upcoming scheduled runs",
        &["scheduled_list", "scheduled_show"],
    ),
    ("cron job", &["scheduled_create", "scheduled_list"]),
    ("pause the recurring prompt", &["scheduled_pause"]),
    ("read lines of a file", &["file_read"]),
    ("logs of a service", &["service_read"]),
    ("git diff", &["file_diff", "file_list_changes"]),
    ("uncommitted changes", &["file_list_changes", "file_diff"]),
    ("agent waiting for input", &["session_show", "session_list"]),
    ("answer the agent's question", &["session_reply"]),
    ("start a coding agent on a task", &["session_launch"]),
    ("hand off work to claude", &["session_launch"]),
    (
        "type into a terminal",
        &["session_send", "session_send_keys"],
    ),
    ("find a file by name", &["file_search_paths"]),
    ("grep text in files", &["file_search"]),
    (
        "see the screenshot an agent made",
        &["file_list_images", "file_read_image"],
    ),
    ("file a bug", &["issue_create"]),
    ("list open tickets", &["issue_list"]),
    ("machine cpu and memory", &["host_show"]),
    ("quota left on claude", &["harness_show_quota"]),
    ("add a hook", &["harness_create_hook"]),
    ("edit a skill", &["harness_read", "harness_write"]),
    ("use the grilling skill", &["skill_read", "skill_search"]),
    ("which skills can an agent use here", &["skill_search"]),
    ("rename a session", &["session_edit"]),
    ("copy a file to another folder", &["file_copy"]),
    ("move a file", &["file_move"]),
    ("abort the run", &["run_abort"]),
    ("wait for the run to finish", &["run_wait"]),
    ("list projects", &["project_list", "project_search"]),
    ("which page is the app showing", &["view_show"]),
    ("show config", &["config_show"]),
    ("which areas are not set up yet", &["area_list"]),
    ("what moved in the last deploy", &["version_list"]),
    ("patch notes", &["version_list"]),
    ("saved agents track record", &["agent_show", "agent_record"]),
    ("create a relay", &["relay_create"]),
    ("merge the run's branch", &["run_land"]),
    ("close a ticket", &["issue_edit"]),
    ("reopen the bug", &["issue_edit"]),
    ("assign the bead to me", &["issue_claim", "issue_edit"]),
    ("claim a task", &["issue_claim"]),
    ("drop my claim", &["issue_release"]),
    ("unassign the issue", &["issue_release", "issue_edit"]),
    ("mark a bead as blocked by another", &["issue_link"]),
    ("duplicate of another issue", &["issue_link"]),
    ("add a note to a bead", &["issue_comment"]),
    ("what needs my attention", &["attention_show"]),
    ("what changed since I last looked", &["attention_show"]),
    ("show the overview", &["attention_show"]),
    ("search the brain", &["brain_search"]),
    ("ask the company brain a question", &["brain_ask"]),
    ("list the topics in the brain", &["brain_map"]),
    ("fix a wrong fact on a brain page", &["brain_edit_page"]),
];

/// Intents that differ only in the form of a word (ahjo-k1dq.16), measured
/// apart so that the figures of the others stay comparable.
const WORD_FORMS: &[Query] = &[
    ("comment on issue", &["issue_comment"]),
    ("comments on an issue", &["issue_list_comments"]),
];

/// The Desk's questions (ahjo-ljqb.2), measured apart for the same reason. The
/// first four are what a chat tried on 2026-12-25.
const DESK: &[Query] = &[
    ("desk answer", &["ask_answer"]),
    ("answer ask", &["ask_answer"]),
    ("list desk asks", &["ask_list"]),
    ("completion notice", &["ask_show", "ask_list", "ask_read"]),
    ("open questions", &["ask_list"]),
    ("what is waiting for me", &["ask_list"]),
    (
        "submit my answer to a question on the desk",
        &["ask_answer"],
    ),
];

/// The Desk's that its vocabulary was not tuned on.
const DESK_HELD_OUT: &[Query] = &[
    ("which decisions are open on the desk", &["ask_list"]),
    ("comment on a desk question", &["ask_comment"]),
    ("find the ask about ropes", &["ask_search"]),
    ("show ask AH194", &["ask_show"]),
    ("read an earlier round of an ask", &["ask_read"]),
    (
        "pick an option on the desk for me",
        &["ask_answer", "ask_show"],
    ),
];

/// What was tried on the user's node on 2027-01-02, when four of these missed
/// (ahjo-38ri0). Git's history is not among them: no command gives it, which
/// the answer says.
const TRIED: &[Query] = &[
    ("close a session", &["session_delete"]),
    ("end a session", &["session_delete"]),
    ("kill a session", &["session_delete"]),
    ("stop a session", &["session_delete"]),
    ("list open desk questions", &["ask_list"]),
    ("answer a desk question", &["ask_answer"]),
    ("what is waiting for the user", &["ask_list"]),
    ("comment on a desk ask", &["ask_comment"]),
    (
        "send a note to the brain inbox",
        &["brain_propose_context", "brain_ingest_source"],
    ),
    (
        "save research in the brain",
        &[
            "brain_ingest_source",
            "brain_propose_context",
            "brain_write_page",
        ],
    ),
    ("create an issue", &["issue_create"]),
    ("close a bug", &["issue_edit"]),
    ("read what an agent said", &["session_read", "session_show"]),
    ("make a picture", &["media_make"]),
    ("write a file", &["file_write"]),
    ("find a project folder", &["project_search"]),
    (
        "which models can I launch",
        &["session_list_launch_flags", "session_launch"],
    ),
    ("disk space", &["host_show"]),
    ("restart a service", &["service_restart"]),
    ("search inside files", &["file_search"]),
];

/// The groups of questions, by their names in the baseline.
const QUESTIONS: &[(&str, &[Query])] = &[
    ("tuned", TUNED),
    ("held_out", HELD_OUT),
    ("word_forms", WORD_FORMS),
    ("desk", DESK),
    ("desk_held_out", DESK_HELD_OUT),
    ("tried", TRIED),
];

/// Intents written after the vocabulary was, to see that it generalises;
/// the brain's after its tools could be found.
const HELD_OUT: &[Query] = &[
    ("stop the systemd unit", &["service_stop"]),
    ("show me running agents", &["session_list", "session_show"]),
    (
        "what did the agent print",
        &["session_read", "session_show"],
    ),
    ("send a message to a session", &["session_send"]),
    ("press enter in the pane", &["session_send_keys"]),
    ("delete a scheduled prompt", &["scheduled_delete"]),
    ("run the scheduled prompt now", &["scheduled_send"]),
    ("list relay runs", &["run_list"]),
    ("why is my run blocked", &["run_show"]),
    ("resume a blocked run", &["run_resume"]),
    ("list the files in a folder", &["file_list"]),
    ("recently changed files", &["file_list_recent"]),
    ("create a new folder", &["file_create_folder"]),
    ("remove a file", &["file_delete"]),
    ("write text to a file", &["file_write"]),
    ("search issues", &["issue_search"]),
    ("show a bead", &["issue_show"]),
    (
        "which harnesses are installed",
        &["harness_show", "agent_list"],
    ),
    ("switch a hook off", &["harness_switch_hook"]),
    ("create a saved agent", &["agent_create"]),
    ("open a page in the app", &["view_open"]),
    ("find a project folder", &["project_search"]),
    ("service status", &["service_show", "service_list"]),
    ("validate a relay", &["relay_validate"]),
    ("export the relay toml", &["relay_export"]),
    ("comment on a relay", &["relay_comment"]),
    ("resolve a comment", &["relay_resolve"]),
    ("search the scrollback of all sessions", &["session_search"]),
    ("copy a session", &["session_copy"]),
    ("turn mouse mode on", &["session_edit_mouse"]),
    ("host facts", &["host_show"]),
    ("mark the report seen", &["session_mark_seen"]),
    ("create a brain page", &["brain_write_page"]),
    ("history of a brain page", &["brain_page_history"]),
    ("read a brain source", &["brain_read_source"]),
    ("what does the brain know about a person", &["brain_entity"]),
];

const BASELINE: &str = include_str!("mcp_quality.json");

/// What the made-up brain sorts its pages by, as many names as the user's
/// has: a tool's schema lists them.
const BRAIN_SORTS: &str = r#"
entities = ["person", "organization", "project", "product", "system", "place", "concept"]
[kinds.topic]
[kinds.research]
[kinds.note]
[kinds.user-note]
[kinds.source]
[collections.knowledge]
[collections.evidence]
[collections.projects]
[collections.self]
"#;

/// The most a client may have to load, in estimated tokens. The aim is 4,000
/// (ahjo-k1dq.6).
const MOST_TOKENS: u64 = 4_500;

/// The longest description worth its place, in characters.
const LONG: usize = 240;

#[tokio::test(flavor = "multi_thread")]
async fn the_mcp_stays_cheap_to_carry_and_finds_what_agents_ask_for() {
    let brain = Brain::start().await;
    let (desk, _dir) = desk().await;
    let bridges = format!(
        "{}[desk]\nbridge = \"http://{}/mcp/agent\"\n",
        brain.bridge(),
        desk.address
    );
    let Some((_tmux, node)) = fresh_node_with("ahjo-mcp-quality", &bridges) else {
        return;
    };
    let address = node.address;
    let (_, brains) = post(
        brain.server.address,
        "/mcp/agent",
        request("tools/list", json!({})),
    )
    .await;
    let brains = names(&brains);
    // The Desk's are Ahjo's own, so held to the same length, found or listed.
    let asked = request("tools/list", json!({}));
    let (_, desks) = post(desk.address, "/mcp/agent", asked).await;
    for tool in desks["result"]["tools"].as_array().unwrap() {
        let description = tool["description"].as_str().unwrap();
        assert!(description.chars().count() <= LONG, "{description}");
    }
    let desks = names(&desks);
    let mut measured = json!({ "sets": {}, "discovery": {} });

    // A description an agent reads is whole sentences, however its doc
    // comment wraps.
    let (_, every) = post(address, "/mcp", request("tools/list", json!({}))).await;
    let cut: Vec<String> = every["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["name"].as_str().unwrap(),
                t["description"].as_str().unwrap(),
            )
        })
        .filter(|(_, d)| !d.trim_end().ends_with(['.', ')', '?', '`', '"']))
        .map(|(name, d)| format!("{name}: {d}"))
        .collect();
    assert!(
        cut.is_empty(),
        "descriptions cut mid-sentence:\n{}",
        cut.join("\n")
    );

    for set in ahjo::TOOL_SETS {
        let path = format!("/mcp/{}", set.name);
        let (_, listed) = post(address, &path, request("tools/list", json!({}))).await;
        let listed_tools = listed["result"]["tools"].as_array().unwrap();
        let tools = listed_tools.len();
        let names_of = |held: &dyn Fn(&Value) -> bool| -> Vec<Value> {
            let of = listed_tools.iter().filter(|tool| held(tool));
            of.map(|tool| tool["name"].clone()).collect()
        };
        let long = names_of(&|tool| {
            let description = tool["description"].as_str().unwrap_or_default();
            description.chars().count() > LONG
        });
        let unkeyed = names_of(&|tool| {
            tool["annotations"]["readOnlyHint"] != true
                && tool["inputSchema"]["properties"]["idempotency_key"].is_null()
        });
        // The set gives them by names they had before, or have now.
        let theirs = names_of(&|tool| brains.contains(&tool["name"]));
        let named = set
            .forward
            .iter()
            .flat_map(|it| it.lists.unwrap_or_default());
        assert_eq!(theirs.len(), named.count());
        assert!(long.is_empty(), "over {LONG} characters: {long:?}");
        assert!(unkeyed.is_empty(), "changes without a key: {unkeyed:?}");
        let empty = names_of(&|tool| says_nothing(&tool["inputSchema"]));
        assert!(empty.is_empty(), "nulls or empty defaults: {empty:?}");
        let list_bytes = listed["result"].to_string().len();
        let (_, said) = post(address, &path, request("initialize", json!({}))).await;
        let instructions = said["result"]["instructions"].as_str().unwrap();
        measured["sets"][set.name] = json!({
            "tools": tools,
            "list_bytes": list_bytes,
            "instructions_bytes": instructions.len(),
            "tokens_estimate": (list_bytes + instructions.len()) / 4,
        });
        // What a client may show alone is whole sentences.
        let first: String = instructions.chars().take(512).collect();
        let shown = first.split("\n\n").next().unwrap();
        assert!(
            shown.trim_end().ends_with('.'),
            "{path}: the first 512 characters end mid-sentence: {shown}"
        );
    }

    // Where a tool of the Desk's stands among the first for what is not asked of it.
    let mut stray = Vec::new();
    for &(name, queries) in QUESTIONS {
        let (mut at1, mut at3, mut precision, mut bytes) = (0, 0, 0.0, 0);
        let mut missed = Vec::new();
        for (query, answers) in queries {
            let (found, size) = search(address, query).await;
            assert!(size <= 1_000, "{query}: the matches take {size} bytes");
            bytes += size;
            let top: Vec<&str> = found.iter().take(3).map(String::as_str).collect();
            let is_of_desk = answers.iter().any(|name| name.starts_with("ask_"));
            if !is_of_desk && top.iter().any(|n| desks.iter().any(|desk| desk == n)) {
                stray.push(format!("{name}: {query} -> {top:?}"));
            }
            if top.first().is_some_and(|n| answers.contains(n)) {
                at1 += 1;
            } else {
                // Said when the test fails, to see which query moved.
                println!("{name}, not first: {query} -> {top:?}");
            }
            let hits = top.iter().filter(|n| answers.contains(n)).count();
            at3 += usize::from(hits > 0);
            if hits == 0 {
                missed.push(format!("{query} -> {top:?}"));
            }
            if !top.is_empty() {
                precision += hits as f64 / top.len() as f64;
            }
        }
        let n = queries.len() as f64;
        measured["discovery"][name] = json!({
            "queries": queries.len(),
            "recall_at_1": round(at1 as f64 / n),
            "recall_at_3": round(at3 as f64 / n),
            "precision_at_3": round(precision / n),
            "mean_answer_bytes": bytes / queries.len(),
            "missed": missed,
        });
    }

    assert!(
        stray.is_empty(),
        "the Desk's tools are in the way:\n{}",
        stray.join("\n")
    );

    // What a chat is not shown it finds by name: every tool that was listed
    // before the list was cut, and every one of the brain's and the Desk's.
    let theirs = (brains.iter().chain(&desks)).map(|name| name.as_str().unwrap());
    for name in ahjo::ASSISTANT.unlisted.iter().copied().chain(theirs) {
        let (found, _) = search(address, name).await;
        assert_eq!(found, [name]);
    }

    // An exact name gives the input schema, among other words too, whatever
    // command it is of: `searched` holds the answer to its size.
    let every = names(&every);
    let mut whole = 0;
    for name in every.iter().map(|name| name.as_str().unwrap()) {
        for query in [name.to_owned(), format!("exact {name}")] {
            let found = searched(address, &query).await;
            let first = &found["commands"][0];
            // The set leaves some, and some are plumbing: those are not found.
            if first["name"] == name {
                assert!(first["input_schema"].is_object(), "{query}: {found}");
                whole += 1;
            }
        }
    }
    assert!(whole > 100, "{whole} of {} commands found", every.len());

    // A null for a field that may be left out is taken still, though the
    // schema no longer offers it.
    let nulls = json!({ "query": "host_show", "area": null, "cursor": null });
    let params = json!({ "name": "command_search", "arguments": nulls });
    let (_, taken) = post(address, "/mcp/muse", request("tools/call", params)).await;
    assert_eq!(taken["result"]["isError"], false, "{taken}");

    // What the best match has nothing of is said, as when no command does it.
    let found = searched(address, "show git commit history").await;
    let hint = found["hint"].as_str().unwrap_or_default();
    assert!(hint.contains("\"git\""), "{found}");
    assert!(hint.contains("there may be no command for it"), "{found}");

    // Finding nothing costs no more than finding something.
    for query in ["zzyzx", "xylophone quartet rehearsal"] {
        let (found, size) = search(address, query).await;
        assert!(
            found.is_empty() && size <= 1_000,
            "{query}: {size} {found:?}"
        );
    }

    let report = serde_json::to_string_pretty(&measured).unwrap();
    std::fs::write(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("mcp_quality.measured.json"),
        &report,
    )
    .unwrap();
    if std::env::var("AHJO_MCP_BASELINE").as_deref() == Ok("write") {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mcp_quality.json");
        let mut kept = measured.clone();
        for &(name, _) in QUESTIONS {
            kept["discovery"][name]
                .as_object_mut()
                .unwrap()
                .remove("missed");
        }
        // Limits, not what was measured: they change by hand.
        let was: Value = serde_json::from_str(BASELINE).unwrap();
        kept["answers"] = was["answers"].clone();
        std::fs::write(path, serde_json::to_string_pretty(&kept).unwrap() + "\n").unwrap();
        return;
    }
    let baseline: Value = serde_json::from_str(BASELINE).unwrap();
    let mut worse = Vec::new();
    for set in ahjo::TOOL_SETS {
        let (now, was) = (&measured["sets"][set.name], &baseline["sets"][set.name]);
        for key in ["tools", "list_bytes", "instructions_bytes"] {
            let (now, was) = (now[key].as_u64().unwrap(), was[key].as_u64().unwrap_or(0));
            // Small growth passes; more is a decision to record.
            if now * 100 > was * 105 {
                worse.push(format!("{} {key}: {was} -> {now}", set.name));
            }
        }
        let tokens = now["tokens_estimate"].as_u64().unwrap();
        if tokens > MOST_TOKENS {
            worse.push(format!(
                "{}: a client loads about {tokens} tokens, over {MOST_TOKENS}",
                set.name
            ));
        }
    }
    for &(name, _) in QUESTIONS {
        let (now, was) = (&measured["discovery"][name], &baseline["discovery"][name]);
        for key in ["recall_at_1", "recall_at_3", "precision_at_3"] {
            let (now, was) = (now[key].as_f64().unwrap(), was[key].as_f64().unwrap_or(0.0));
            if now + 1e-9 < was {
                worse.push(format!("discovery {name} {key}: {was} -> {now}"));
            }
        }
    }
    assert!(
        worse.is_empty(),
        "the MCP got worse than tests/mcp_quality.json:\n{}\nmeasured:\n{report}\n\
         If this is intended, rerun with AHJO_MCP_BASELINE=write and say why in the commit.",
        worse.join("\n")
    );
}

/// Every tool a connector lists says that it takes no other argument, and
/// refuses one with those it takes (ahjo-5p9l). A key to retry a change with
/// is such an argument on a read: brain_ask has a `key` of its own, and ran
/// without one when given the other.
#[tokio::test(flavor = "multi_thread")]
async fn every_listed_tool_refuses_an_argument_it_does_not_name() {
    let brain = Brain::start().await;
    let Some((_tmux, node)) = fresh_node_with("ahjo-mcp-unknown", &brain.bridge()) else {
        return;
    };
    let refused = async |tool: &str, arguments: Value| -> Value {
        let call = json!({ "name": tool, "arguments": arguments });
        let request = request("tools/call", call.clone());
        let (_, refused) = post(node.address, "/mcp/assistant", request).await;
        assert_eq!(refused["result"]["isError"], true, "{call}: {refused}");
        let said = refused["result"]["content"][0]["text"].as_str().unwrap();
        let said: Value = serde_json::from_str(said).unwrap();
        assert_eq!(said["code"], "invalid_argument", "{call}: {said}");
        said["message"].clone()
    };
    let list = request("tools/list", json!({}));
    let (_, listed) = post(node.address, "/mcp/assistant", list).await;
    for tool in listed["result"]["tools"].as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        let schema = &tool["inputSchema"];
        assert_eq!(schema["additionalProperties"], false, "{name}: {schema}");
        let fields = schema["properties"].as_object().unwrap();
        for stray in ["stray", "idempotency_key"] {
            if fields.contains_key(stray) {
                continue;
            }
            let why = refused(name, json!({ stray: "k1" })).await;
            let why = why.as_str().unwrap();
            let accepted = why
                .strip_prefix(&format!("unknown arguments: {stray}; accepted fields: "))
                .unwrap_or_else(|| panic!("{name}: {why}"));
            let accepted: Vec<&str> = accepted.split(", ").collect();
            for field in fields.keys().filter(|field| *field != "idempotency_key") {
                assert!(accepted.contains(&&**field), "{name}, {field}: {why}");
            }
        }
    }

    // Every tool of the node, the brain and the Desk says so at every depth.
    let (desk, _dir) = desk().await;
    for address in [node.address, brain.server.address, desk.address] {
        let list = request("tools/list", json!({}));
        let (_, listed) = post(address, "/mcp", list).await;
        let tools = listed["result"]["tools"].as_array().unwrap();
        assert!(tools.len() > 15, "{listed}");
        let mut open = Vec::new();
        for tool in tools {
            let name = tool["name"].as_str().unwrap();
            open_objects(&tool["inputSchema"], name, &mut open);
        }
        assert!(
            open.is_empty(),
            "these take any field:\n{}",
            open.join("\n")
        );
    }

    // By its old name and through command_read too, a key beside the
    // arguments or among them.
    let keyed = json!({ "question": "Why oak?", "idempotency_key": "k1" });
    let why = refused("brain_ask", keyed.clone()).await;
    assert_eq!(refused("ask_context", keyed.clone()).await, why);
    for tool in ["brain_ask", "ask_context"] {
        let among = json!({ "command": tool, "arguments": keyed });
        assert_eq!(refused("command_read", among).await, why);
        let beside = json!({ "command": tool, "arguments": { "question": "Why oak?" },
            "idempotency_key": "k1" });
        let why = refused("command_read", beside).await;
        assert!(
            why.as_str().unwrap().contains("command, arguments"),
            "{why}"
        );
    }
}

/// A client of the 2026-07-28 revision needs no `initialize`; a client of
/// an older one still has it, on the same endpoint.
#[tokio::test(flavor = "multi_thread")]
async fn both_protocol_eras_are_served_on_one_endpoint() {
    let Some((_tmux, node)) = fresh_node("ahjo-mcp-eras") else {
        return;
    };
    let address = node.address;
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    for path in ["/mcp", "/mcp/assistant", "/mcp/muse"] {
        let (status, found) = post(
            address,
            path,
            request("server/discover", json!({ "_meta": meta })),
        )
        .await;
        assert_eq!(status, 200, "{path} {found}");
        let result = &found["result"];
        assert_eq!(result["supportedVersions"], json!(["2026-07-28"]));
        assert_eq!(result["resultType"], "complete");
        assert_eq!(
            result["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
            "ahjo"
        );
        assert!(result["instructions"].as_str().is_some());

        let (status, listed) = post(
            address,
            path,
            request("tools/list", json!({ "_meta": meta })),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(listed["result"]["cacheScope"], "private");
        assert!(listed["result"]["ttlMs"].as_u64().is_some());
        let modern: Vec<Value> = names(&listed);

        // The older era: initialize, then the same tools, in the same order.
        let (status, said) = post(
            address,
            path,
            request("initialize", json!({ "protocolVersion": "2025-11-25" })),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(said["result"]["protocolVersion"], "2025-11-25");
        let (_, listed) = post(address, path, request("tools/list", json!({}))).await;
        assert!(listed["result"].get("resultType").is_none());
        assert_eq!(names(&listed), modern, "{path}");
    }

    // A revision it does not speak is named with the ones it does.
    let (status, refused) = post(
        address,
        "/mcp/assistant",
        request(
            "tools/list",
            json!({ "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2099-01-01",
                "io.modelcontextprotocol/clientCapabilities": {},
            }}),
        ),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(refused["error"]["code"], -32022);
    assert_eq!(refused["error"]["data"]["supported"], json!(["2026-07-28"]));
    // Older methods are not the new era's.
    let (status, ping) = post(
        address,
        "/mcp/assistant",
        request("ping", json!({ "_meta": meta })),
    )
    .await;
    assert_eq!(
        (status, ping["error"]["code"].clone()),
        (404, json!(-32601))
    );
}

/// A change retried with its idempotency key after the answer was lost
/// happens once (through `command_change` too: node-kit's tool set test).
#[tokio::test(flavor = "multi_thread")]
async fn a_retried_change_with_its_key_happens_once() {
    let Some((tmux, node)) = fresh_node("ahjo-mcp-once") else {
        return;
    };
    let address = node.address;
    let listed = post(address, "/mcp", request("tools/list", json!({})))
        .await
        .1;
    let schema = |name: &str| {
        listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap()["inputSchema"]
            .clone()
    };
    // Offered on every change, and not on a read.
    assert!(schema("scheduled_create")["properties"]["idempotency_key"].is_object());
    assert!(schema("file_create_folder")["properties"]["idempotency_key"].is_object());
    assert!(schema("file_list")["properties"]["idempotency_key"].is_null());

    tmux.new_session("worker", 80, 24);
    let create = |name: &str, key: &str| {
        json!({ "name": name, "prompt": "check in", "sessions": ["worker"],
                "every": 60, "paused": true, "idempotency_key": key })
    };
    let call = |arguments: Value| {
        request(
            "tools/call",
            json!({ "name": "scheduled_create", "arguments": arguments }),
        )
    };
    let (_, first) = post(address, "/mcp", call(create("daily", "k1"))).await;
    assert_eq!(first["result"]["isError"], false, "{first}");
    let (_, again) = post(address, "/mcp", call(create("daily", "k1"))).await;
    assert_eq!(again["result"], first["result"]);
    let (_, conflict) = post(address, "/mcp", call(create("weekly", "k1"))).await;
    let said: Value =
        serde_json::from_str(conflict["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(said["code"], "idempotency_conflict", "{conflict}");

    let (_, listed) = post(
        address,
        "/mcp",
        request(
            "tools/call",
            json!({ "name": "scheduled_list", "arguments": {} }),
        ),
    )
    .await;
    let made = listed["result"]["structuredContent"].to_string();
    assert_eq!(made.matches("\"daily\"").count(), 1, "{made}");
    drop(tmux);
}

/// Whether `schema` holds a null as the default of a field, or a field that
/// may be left out and says it may be null too.
fn says_nothing(schema: &Value) -> bool {
    let needed = schema["required"].as_array();
    let field = |(name, field): (&String, &Value)| {
        let optional = needed.is_none_or(|needed| !needed.iter().any(|n| n == name));
        let nullable = field["type"]
            .as_array()
            .is_some_and(|t| t.contains(&json!("null")))
            || (field["anyOf"].as_array())
                .is_some_and(|some| some.iter().any(|one| one["type"] == "null"));
        let empty = field
            .get("default")
            .is_some_and(|d| d.is_null() || *d == false);
        (optional && nullable) || empty || says_nothing(field)
    };
    schema["properties"]
        .as_object()
        .is_some_and(|fields| fields.iter().any(field))
}

fn round(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn request(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })
}

fn names(listed: &Value) -> Vec<Value> {
    listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].clone())
        .collect()
}

/// `command_search`'s names for `query` on the assistant set, and the size
/// of its answer without a schema.
async fn search(address: SocketAddr, query: &str) -> (Vec<String>, usize) {
    let mut found = searched(address, query).await;
    let mut names = Vec::new();
    for command in found["commands"].as_array_mut().unwrap() {
        command.as_object_mut().unwrap().remove("input_schema");
        names.push(command["name"].as_str().unwrap().to_owned());
    }
    (names, found.to_string().len())
}

/// Adds to `open` where in `schema` an object names its fields and does not
/// say that it takes no other.
fn open_objects(schema: &Value, at: &str, open: &mut Vec<String>) {
    if schema["properties"].is_object() && schema.get("additionalProperties").is_none() {
        open.push(at.to_owned());
    }
    let inner: Vec<(String, &Value)> = match schema {
        Value::Object(fields) => fields.iter().map(|(key, of)| (key.clone(), of)).collect(),
        Value::Array(items) => (items.iter().enumerate())
            .map(|(key, of)| (key.to_string(), of))
            .collect(),
        _ => return,
    };
    for (key, of) in inner {
        open_objects(of, &format!("{at}/{key}"), open);
    }
}

/// The commands whose schema alone takes about 2,000 bytes or more. Asked for
/// by name they are given whole, as a caller could not run them from a part;
/// a search in words answers without the schema. Each with the most bytes its
/// answer may take: raise one only on purpose. relay_edit's is what its 33
/// operations take, a quarter of it the whole card that `restore_card` puts
/// back, and relay_apply's a whole relay document (ahjo-2hkb).
const LARGE_SCHEMAS: &[(&str, usize)] = &[
    ("event_list", 3_000),
    ("issue_edit", 2_500),
    ("relay_apply", 8_400),
    ("relay_edit", 29_000),
    ("relay_run", 2_250),
    ("session_launch", 2_200),
];

/// What `command_search` answers `query` on the assistant set: at most
/// 2,000 bytes, a schema and all, but for each of `LARGE_SCHEMAS` by name.
async fn searched(address: SocketAddr, query: &str) -> Value {
    let (_, answer) = post(
        address,
        "/mcp/assistant",
        request(
            "tools/call",
            json!({ "name": "command_search", "arguments": { "query": query } }),
        ),
    )
    .await;
    let found = answer["result"]["structuredContent"].clone();
    assert!(found["commands"].is_array(), "{query}: {answer}");
    let size = found.to_string().len();
    let large = (LARGE_SCHEMAS.iter()).find(|(name, _)| query.ends_with(name));
    let most = large.map_or(2_000, |(_, most)| *most);
    assert!(size <= most, "{query}: {size} bytes: {found}");
    found
}

/// One JSON-RPC message to `path`: the HTTP status and the answer.
async fn post(address: SocketAddr, path: &str, message: Value) -> (u16, Value) {
    let body = message.to_string();
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

/// A node of the test's own with its own tmux server and a files root;
/// `None` where there is no tmux.
fn fresh_node(label: &str) -> Option<(Server, Node)> {
    fresh_node_with(label, "")
}

/// Ahjo Brain's own server, over a made-up brain in a folder of its own.
struct Brain {
    server: product::Server,
    _dir: tempfile::TempDir,
}

impl Brain {
    async fn start() -> Brain {
        Brain::holding(&[]).await
    }

    /// One with these pages, each its path and text.
    async fn holding(texts: &[(String, String)]) -> Brain {
        let dir = tempfile::tempdir().unwrap();
        let pages = dir.path().join("pages");
        std::fs::create_dir(&pages).unwrap();
        std::fs::write(pages.join("brain.toml"), BRAIN_SORTS).unwrap();
        for (path, text) in texts {
            let page = pages.join(path);
            std::fs::create_dir_all(page.parent().unwrap()).unwrap();
            std::fs::write(page, text).unwrap();
        }
        // It searches by words alone: the folder of its model is not there.
        let config = "[server]\ndata = \"data\"\nlisten = \"127.0.0.1:0\"\n\
                      [brain]\npages = \"pages\"\nmodel = \"none\"\n";
        let file = dir.path().join("main.toml");
        std::fs::write(&file, config).unwrap();
        let instance = Instance::load(product::BRAIN, &file).unwrap();
        let server = product::serve(&instance, &[ahjo_brain_server::LISTING]).await;
        Brain {
            server: server.unwrap(),
            _dir: dir,
        }
    }

    /// The config of a node that forwards its tools.
    fn bridge(&self) -> String {
        format!(
            "[brain]\nbridge = \"http://{}/mcp/agent\"\n",
            self.server.address
        )
    }
}

/// Ahjo Desk's own server with one empty desk, in a folder of its own.
async fn desk() -> (product::Server, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.toml");
    let config = "[server]\ndata = \"data\"\nlisten = \"127.0.0.1:0\"\n";
    std::fs::write(&file, config).unwrap();
    let instance = Instance::load(product::DESK, &file).unwrap();
    let server = product::serve(&instance, &[ahjo_desk_server::LISTING]).await;
    (server.unwrap(), dir)
}

/// As [`fresh_node`], with `more` config after its own.
fn fresh_node_with(label: &str, more: &str) -> Option<(Server, Node)> {
    Some(fresh_node_on(Server::start_in(label)?, more))
}

/// A node on `tmux`, which finds a test's stand-ins for other programs in
/// the `bin` of its folder.
fn fresh_node_on(tmux: Server, more: &str) -> (Server, Node) {
    let config = tmux.dir().join("config.toml");
    std::fs::write(
        &config,
        format!(
            "[terminals]\nsocket = {:?}\n[media]\nprogram = \"media-gen\"\n\
             [files]\nroots = [{:?}]\n{more}",
            tmux.socket_path(),
            tmux.dir()
        ),
    )
    .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ahjo"));
    let mut path = std::ffi::OsString::from(tmux.dir().join("bin"));
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap_or_default());
    command
        .args(["serve", "--config"])
        .arg(&config)
        .env("PATH", path);
    let node = Node::start(&mut command, "127.0.0.1:0".parse().unwrap());
    (tmux, node)
}
