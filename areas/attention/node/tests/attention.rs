//! The attention area on a node with the areas it reads: terminals over a real
//! tmux on a scratch socket, scheduled prompts, issues from a stand-in
//! `bd`, and relays with the lab executor. What needs attention appears
//! with a reference its own command takes; an area turned off is named
//! unavailable. Linux and macOS only; skips without tmux unless
//! `AHJO_REQUIRE_TMUX=1`.
#![cfg(unix)]

use std::sync::OnceLock;
use std::time::Duration;

use ahjo_node_kit::{Built, Listing, Setup};
use ahjo_testkit::node::Node;
use ahjo_testkit::tmux::{Server, eventually, session_text};
use serde_json::{Value, json};

static BD: OnceLock<String> = OnceLock::new();

fn issue(setup: &Setup) -> anyhow::Result<Built> {
    ahjo_issue::build_with(
        setup,
        ahjo_issue::Bd::new(BD.get().unwrap()),
        ahjo_issue::Gh::default(),
    )
}

fn relays(setup: &Setup) -> anyhow::Result<Built> {
    ahjo_relays::build_with_executor(setup, Some(Box::new(ahjo_relay_engine::LabExecutor)))
}

const AREAS: &[Listing] = &[
    ahjo_terminals::LISTING,
    ahjo_scheduled::LISTING,
    Listing {
        build: &issue,
        ..ahjo_issue::LISTING
    },
    Listing {
        build: &relays,
        ..ahjo_relays::LISTING
    },
    ahjo_attention::LISTING,
];

const BEADS: &str = r#"[
  {"id": "tst-1", "title": "Make the attention read", "status": "in_progress", "priority": 1,
   "issue_type": "task", "assignee": "agent-one", "created_at": "2026-12-01T10:00:00Z",
   "updated_at": "2026-12-03T10:00:00Z"},
  {"id": "tst-2", "title": "Read it on the phone", "status": "open", "priority": 2,
   "issue_type": "task", "created_at": "2026-12-01T10:00:00Z",
   "updated_at": "2026-12-01T10:00:00Z"}
]"#;

/// A relay whose one step's result its gate always fails, and whose spent
/// limit then waits.
fn relay() -> String {
    let solo = include_str!("../../../relays/node/tests/fixtures/solo-lab.relay.toml")
        .replace("to = \"end_done:in\"", "to = \"gate_review:in\"");
    format!(
        "{solo}\n[[gate]]\nid = \"gate_review\"\ntitle = \"Review\"\nkinds = [\"code\"]\n\
         check = \"output_contains\"\ncheck_version = \"1\"\ncheck_value = \"never said\"\n\n\
         [[wire]]\nid = \"edge_pass\"\nfrom = \"gate_review:pass\"\nto = \"end_done:in\"\n\n\
         [[wire]]\nid = \"edge_fail\"\nfrom = \"gate_review:fail\"\nto = \"fmn_work:port_in\"\n\n\
         [[limit]]\nid = \"lim_stop\"\ntitle = \"Try once\"\nscope = \"fmn_work\"\n\
         attempts = 1\nwhen_spent = \"stop\"\n"
    )
}

fn lines<'a>(shown: &'a Value, path: &[&str]) -> &'a Vec<Value> {
    let mut at = shown;
    for key in path {
        at = &at[key];
    }
    at["lines"]
        .as_array()
        .unwrap_or_else(|| panic!("{path:?} has lines: {shown}"))
}

fn find<'a>(lines: &'a [Value], reference: &str) -> &'a Value {
    lines
        .iter()
        .find(|line| line["ref"] == reference)
        .unwrap_or_else(|| panic!("{reference} among {lines:?}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn what_needs_attention_appears_with_references_its_commands_take() {
    let Some(tmux) = Server::start_in("attention") else {
        return;
    };
    tmux.new_session("alpha", 100, 30);
    tmux.new_session("beta", 100, 30);
    let store = ahjo_testkit::fresh_dir("attention-store");
    ahjo_testkit::beads::store(&store, "tst");
    std::fs::write(store.join(".beads/list.json"), BEADS).unwrap();
    let bd = store.join("fake-bd");
    ahjo_testkit::tmux::write_script(
        &bd,
        "#!/bin/sh\ncase \"$2\" in config) printf '{\"value\":\"tst\"}';; list) while [ -f .beads/hold ]; do sleep 0.05; done; cat .beads/list.json;; comments) printf '[]';; *) exit 1;; esac\n",
    );
    BD.set(bd.display().to_string()).unwrap();
    let config = format!(
        "[terminals]\nsocket = {:?}\n[issue]\nprojects = [\"beads {}\"]\n",
        tmux.socket_path(),
        store.display()
    );
    let node = Node::start(AREAS, &config).await.unwrap();
    let sessions = node.sessions();
    eventually("alpha's pane read", || {
        session_text(sessions.as_ref(), "alpha")?
            .contains('$')
            .then_some(())
    })
    .await;

    // alpha's agent asks for permission, as Claude Code's hook reports it.
    let listed = node.call("session_list", json!({})).await.unwrap();
    let alpha = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "alpha")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let args = [
        format!(
            "{}/api/agent/event?session=%24{}&event=needs-input",
            node.url(),
            &alpha[1..]
        ),
        r#"{"message":"Claude needs your permission to use Bash","notification_type":"permission_prompt"}"#
            .to_owned(),
    ];
    tokio::task::spawn_blocking(move || ahjo_node_kit::hook::report(&args))
        .await
        .unwrap();

    // A prompt for beta, whose name another session takes: held.
    let created = node
        .call(
            "scheduled_create",
            json!({"name": "nightly", "prompt": "echo hi", "sessions": ["beta"], "every": 60}),
        )
        .await
        .unwrap();
    let prompt = created["scheduled_prompt"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let beta = || (sessions.list().into_iter()).find(|session| session.name == "beta");
    let first = beta().unwrap().id;
    tmux.run(&["kill-session", "-t", "beta"]);
    tmux.new_session("beta", 100, 30);
    // Until the node has listed the new one, a send would fail on the old.
    eventually("the other beta listed", || {
        beta().filter(|session| session.id != first)
    })
    .await;
    let refused = node
        .call("scheduled_send", json!({"id": prompt}))
        .await
        .unwrap_err();
    assert!(refused.message.contains("held"), "{refused}");

    // A run whose spent limit waits, as a node from before AH160 started it.
    let folder = node.dir().join("relays/relays");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("hello.relay.toml"), relay()).unwrap();
    std::fs::write(node.dir().join("relays/old-node-runs"), "").unwrap();
    let started = node
        .call(
            "relay_run",
            json!({"relay": "hello", "inputs": {"brief": "hi"}}),
        )
        .await
        .unwrap();
    let run = started["run_id"].as_str().unwrap().to_owned();
    let waited = node
        .call("run_wait", json!({"run": run, "timeout":60}))
        .await
        .unwrap();
    assert_eq!(waited["status"], "blocked", "{waited}");

    let shown = node.call("attention_show", json!({})).await.unwrap();
    let text = shown.to_string();
    assert!(shown.get("unavailable").is_none(), "{text}");
    let attention = lines(&shown, &["attention"]);
    let asking = find(attention, &alpha);
    assert_eq!(asking["name"], "alpha");
    assert!(
        asking["why"]
            .as_str()
            .unwrap()
            .contains("Claude needs your permission"),
        "{asking}"
    );
    assert_eq!(asking["next"], format!("ahjo session show '{alpha}'"));
    let blocked = find(attention, &run);
    assert_eq!(blocked["next"], format!("ahjo run show {run}"));
    assert_eq!(blocked["why"], "blocked: limit_reached", "{blocked}");
    find(lines(&shown, &["runs", "waiting"]), &run);
    // Nobody works on what agent-one holds; work never started is no news.
    let look = lines(&shown, &["issues", "look"]);
    assert_eq!(look.len(), 1, "{look:?}");
    let left = find(look, "tst-1");
    assert_eq!(left["why"], "nobody on it: agent-one has no live session");
    assert_eq!(left["next"], "ahjo issue show tst-1");
    let issue = node.call("issue_show", json!({"ref": "tst-1"})).await;
    let standing = &issue.unwrap()["standing"];
    assert_eq!(standing["stand"], "look", "{standing}");
    assert_eq!(standing["reason"], "nobody_on_it", "{standing}");
    let held = find(attention, &prompt);
    assert!(
        held["why"].as_str().unwrap().starts_with("held: "),
        "{held}"
    );
    let doing = find(lines(&shown, &["issues", "in_progress"]), "tst-1");
    assert_eq!(doing["name"], "Make the attention read");
    assert_eq!(doing["why"], "held by agent-one", "{doing}");
    let project = &shown["issues"]["projects"][0];
    assert_eq!(project["open"], 2, "{project}");
    assert_eq!(project["in_progress"], 1, "{project}");
    assert_eq!(shown["sessions"]["total"], 2, "{text}");
    assert_eq!(shown["sessions"]["needs_input"], 0, "{text}");

    // Each reference is what its command takes.
    node.call("session_show", json!({"session": alpha}))
        .await
        .unwrap();
    node.call("run_show", json!({"run": run})).await.unwrap();
    node.call("scheduled_show", json!({"id": prompt}))
        .await
        .unwrap();
    node.call("issue_show", json!({"ref": "tst-1"}))
        .await
        .unwrap();

    // Since now, the lines with a time of their own go; the held prompt,
    // which has none, and the counts stay.
    let since = shown["at"].as_str().unwrap();
    tokio::time::sleep(Duration::from_millis(10)).await;
    let later = node
        .call("attention_show", json!({"since": since}))
        .await
        .unwrap();
    let attention = lines(&later, &["attention"]);
    assert_eq!(
        attention
            .iter()
            .map(|line| line["ref"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [prompt.as_str()],
        "{later}"
    );
    assert_eq!(later["sessions"]["total"], 2);
    let refused = node
        .call("attention_show", json!({"since": "yesterday"}))
        .await
        .unwrap_err();
    assert_eq!(refused.code, "invalid_argument");

    // While bd still prints a store that changed, its issues are told as
    // they were, and it is said that they are (ahjo-k1dq.18).
    std::fs::write(store.join(".beads/hold"), "").unwrap();
    ahjo_testkit::beads::write(&store, "list.json", "[]");
    let behind = node.call("attention_show", json!({})).await.unwrap();
    std::fs::remove_file(store.join(".beads/hold")).unwrap();
    assert_eq!(behind["issues"]["projects"][0]["open"], 2, "{behind}");
    let unavailable = &behind["unavailable"][0];
    assert_eq!(unavailable["part"], "issues", "{behind}");
    assert_eq!(unavailable["code"], "earlier", "{behind}");
    node.stop().await;
    std::fs::remove_dir_all(store).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_area_turned_off_or_missing_is_named_unavailable() {
    let Some(tmux) = Server::start_in("attention-off") else {
        return;
    };
    tmux.new_session("alpha", 100, 30);
    let config = format!(
        "[terminals]\nsocket = {:?}\n[scheduled]\nenabled = false\n",
        tmux.socket_path()
    );
    let node = Node::start(
        &[
            ahjo_terminals::LISTING,
            ahjo_scheduled::LISTING,
            ahjo_attention::LISTING,
        ],
        &config,
    )
    .await
    .unwrap();
    let shown = node.call("attention_show", json!({})).await.unwrap();
    let unavailable = shown["unavailable"].as_array().unwrap();
    let part = |name: &str| {
        unavailable
            .iter()
            .find(|part| part["part"] == name)
            .unwrap_or_else(|| panic!("{name} in {shown}"))
    };
    assert_eq!(part("scheduled")["code"], "area_off");
    assert_eq!(part("scheduled")["command"], "scheduled_list");
    assert_eq!(part("runs")["code"], "unknown_command");
    assert_eq!(part("issues")["code"], "unknown_command");
    assert_eq!(shown["sessions"]["total"], 1, "{shown}");

    // A server that refuses its listing: its sessions are told as they were,
    // and it is said that they are (ahjo-uruy).
    use std::os::unix::fs::PermissionsExt;
    let socket = tmux.socket_path().to_owned();
    let mode = |mode| std::fs::set_permissions(&socket, PermissionsExt::from_mode(mode)).unwrap();
    mode(0o000);
    let shown = node.call("attention_show", json!({})).await;
    mode(0o700);
    let shown = shown.unwrap();
    assert_eq!(shown["sessions"]["total"], 1, "{shown}");
    let unavailable = shown["unavailable"].as_array().unwrap();
    let sessions = unavailable.iter().find(|part| part["part"] == "sessions");
    let sessions = sessions.unwrap_or_else(|| panic!("sessions in {shown}"));
    assert_eq!(sessions["code"], "unlisted", "{shown}");
    assert_eq!(sessions["command"], "session_list", "{shown}");
    node.stop().await;
}

/// Runs that could not be read are said to be missing, in one line however
/// many there are (ahjo-cr70).
#[tokio::test(flavor = "multi_thread")]
async fn runs_that_could_not_be_read_are_said() {
    let relays = Listing {
        build: &relays,
        ..ahjo_relays::LISTING
    };
    // Relays starts only beside sessions and issues.
    let sessions = ahjo_testkit::sessions::LISTING;
    let areas = [
        sessions,
        ahjo_issue::LISTING,
        relays,
        ahjo_attention::LISTING,
    ];
    let node = Node::start(&areas, "").await.unwrap();
    let folder = node.dir().join("relays/runs");
    std::fs::create_dir_all(&folder).unwrap();
    let why = "run_1.ndjson, line 1, column 5: cut off before its end. Repair it, or move the \
               run's files (run_1.*) out of the relays' runs folder";
    for (n, which) in [
        (1, "run run_1 is not told"),
        (2, "2 runs are not told, run_1 the first"),
    ] {
        let told = format!("{which}: {why}");
        std::fs::write(folder.join(format!("run_{n}.ndjson")), "torn").unwrap();
        let shown = node.call("attention_show", json!({})).await.unwrap();
        let unavailable = shown["unavailable"].as_array().unwrap().iter();
        let runs: Vec<&Value> = unavailable.filter(|part| part["part"] == "runs").collect();
        assert_eq!(runs.len(), 1, "{shown}");
        assert_eq!(runs[0]["code"], "unread", "{shown}");
        assert_eq!(runs[0]["message"], told, "{shown}");
    }
    node.stop().await;
}
