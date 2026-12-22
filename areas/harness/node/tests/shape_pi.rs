//! What shapes a Pi agent, read from a scratch home and project: no
//! folder trust, context files from every ancestor, and extensions as
//! its hooks.
use ahjo_testkit::{fresh_dir, node::Node, sessions};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn put(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

struct World {
    home: PathBuf,
    srv: PathBuf,
    project: PathBuf,
    dir: PathBuf,
}

fn world() -> World {
    let home = fresh_dir("ahjo-harness-pi-home");
    let srv = fresh_dir("ahjo-harness-pi-srv");
    let project = srv.join("proj");
    let dir = project.join("src");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    put(&project.join(".git/HEAD"), "ref: refs/heads/main\n");
    std::fs::create_dir_all(&dir).unwrap();
    put(&srv.join("AGENTS.md"), "Shared rules.\n");
    // The user's own files, in the agent folder.
    let agent = home.join(".pi/agent");
    put(&agent.join("AGENTS.md"), "Mine.\n");
    put(&agent.join("SYSTEM.md"), "My system prompt.\n");
    put(
        &agent.join("settings.json"),
        &json!({"defaultProvider": "anthropic", "defaultModel": "sonnet", "theme": "dark"})
            .to_string(),
    );
    put(
        &agent.join("models.json"),
        &json!({"providers": {"mine": {"apiKey": "wren"}}}).to_string(),
    );
    put(&agent.join("auth.json"), "{\"anthropic\": \"wren\"}\n");
    put(
        &agent.join("skills/userone/SKILL.md"),
        "---\nname: userone\ndescription: The user's.\n---\n",
    );
    put(
        &agent.join("skills/shared/SKILL.md"),
        "---\nname: shared\ndescription: The user's shared.\n---\n",
    );
    put(
        &agent.join("extensions/mine.ts"),
        "export default function (pi) {\n  pi.on(\"session_start\", () => {});\n  pi.registerTool({});\n}\n",
    );
    // The project.
    put(&project.join("AGENTS.md"), "Project rules.\n");
    put(&project.join("CLAUDE.md"), "Project Claude rules.\n");
    put(&dir.join("AGENTS.md"), "Src rules.\n");
    put(&dir.join(".pi/SYSTEM.md"), "Project system prompt.\n");
    put(
        &dir.join(".pi/settings.json"),
        &json!({"defaultModel": "opus", "skills": ["!skills/quiet/**"]}).to_string(),
    );
    put(
        &dir.join(".pi/skills/mine/SKILL.md"),
        "---\nname: mine\ndescription: The project's.\n---\n",
    );
    put(
        &dir.join(".pi/skills/shared/SKILL.md"),
        "---\nname: shared\ndescription: The project's shared.\n---\n",
    );
    put(
        &dir.join(".pi/skills/quiet/SKILL.md"),
        "---\nname: quiet\ndescription: Switched off.\n---\n",
    );
    put(
        &dir.join(".pi/skills/shy/SKILL.md"),
        "---\nname: shy\ndescription: Only by name.\ndisable-model-invocation: true\n---\n",
    );
    put(
        &dir.join(".pi/skills/nodesc/SKILL.md"),
        "---\nname: nodesc\n---\n",
    );
    put(
        &dir.join(".pi/extensions/guard.ts"),
        "export default function (pi) {\n  pi.on(\"tool_call\", () => {});\n}\n",
    );
    // A nested repository.
    let nested = project.join("nested");
    std::fs::create_dir_all(nested.join(".git")).unwrap();
    put(&nested.join(".git/HEAD"), "ref: refs/heads/main\n");
    put(&nested.join("AGENTS.md"), "Nested rules.\n");
    World {
        home,
        srv,
        project,
        dir,
    }
}

fn find<'a>(v: &'a Value, list: &str, key: &str, want: &str) -> &'a Value {
    v[list]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i[key].as_str() == Some(want))
        .unwrap_or_else(|| panic!("no {list} with {key}={want}: {v:#}"))
}

fn instruction<'a>(v: &'a Value, path: &Path) -> &'a Value {
    find(v, "instructions", "path", &path.to_string_lossy())
}

#[tokio::test(flavor = "multi_thread")]
async fn pi_reads_every_ancestor_and_trusts_nothing() {
    let w = world();
    let config = format!("[harness]\nhome = {:?}\npath = []\n", w.home);
    let node = Node::start(&[sessions::LISTING, ahjo_harness::LISTING], &config)
        .await
        .unwrap();
    let p = |path: &Path| path.to_string_lossy().into_owned();
    let agent = w.home.join(".pi/agent");
    let v = node
        .call(
            "harness_show_shape",
            json!({"dir": p(&w.dir), "harness": "pi"}),
        )
        .await
        .unwrap();
    assert_eq!(v["harness"], "pi");
    assert_eq!(v["root"], p(&w.project));
    // Credentials and a model key are never shown.
    assert!(!v.to_string().contains("wren"), "{v:#}");
    assert_eq!(v["servers"].as_array().unwrap().len(), 0);

    // Instructions in load order: the project's SYSTEM.md (the agent
    // folder's is off), the agent folder's context, then every
    // ancestor down to the folder, one per folder.
    let paths: Vec<&str> = v["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["path"].as_str().unwrap())
        .collect();
    let at = |path: &Path| paths.iter().position(|x| *x == p(path)).unwrap();
    assert!(at(&w.dir.join(".pi/SYSTEM.md")) < at(&agent.join("AGENTS.md")));
    assert!(at(&agent.join("AGENTS.md")) < at(&w.srv.join("AGENTS.md")));
    assert!(at(&w.srv.join("AGENTS.md")) < at(&w.project.join("AGENTS.md")));
    assert!(at(&w.project.join("AGENTS.md")) < at(&w.dir.join("AGENTS.md")));
    assert_eq!(instruction(&v, &agent.join("SYSTEM.md"))["load"], "off");
    assert_eq!(
        instruction(&v, &w.srv.join("AGENTS.md"))["origin"],
        "ancestor"
    );
    assert_eq!(
        instruction(&v, &w.project.join("CLAUDE.md"))["load"],
        "off",
        "AGENTS.md in the folder is read instead"
    );

    // Skills: the project's win, a settings pattern switches one off,
    // one with no description does not load, one is by name only.
    assert_eq!(find(&v, "skills", "name", "mine")["load"], "start");
    assert_eq!(find(&v, "skills", "name", "userone")["load"], "start");
    let shared: Vec<&Value> = v["skills"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["name"] == "shared")
        .collect();
    assert!(
        shared
            .iter()
            .any(|s| s["origin"] == "project" && s["load"] == "start")
            && shared
                .iter()
                .any(|s| s["origin"] == "user" && s["load"] == "off"),
        "{shared:#?}"
    );
    assert_eq!(find(&v, "skills", "name", "quiet")["load"], "off");
    assert_eq!(find(&v, "skills", "name", "nodesc")["load"], "off");
    let shy = find(&v, "skills", "name", "shy");
    assert_eq!(shy["load"], "start");
    assert!(shy["why"].as_str().unwrap().contains("only when asked"));

    // Extensions are the hooks, by the events their text names.
    let guard = find(&v, "hooks", "event", "tool_call");
    assert_eq!(guard["kind"], "extension");
    assert_eq!(guard["on"], true);
    assert_eq!(guard["origin"], "project");
    let mine = find(&v, "hooks", "event", "session_start");
    assert_eq!(mine["origin"], "user");
    assert!(mine["note"].as_str().unwrap().contains("registers a tool"));

    // The project's setting wins; the user's is overridden.
    let models: Vec<&Value> = v["settings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["key"] == "defaultModel")
        .collect();
    assert!(
        models
            .iter()
            .any(|s| s["value"] == "opus" && s["overridden"] == false)
            && models
                .iter()
                .any(|s| s["value"] == "sonnet" && s["overridden"] == true),
        "{models:#?}"
    );

    // Facts: no trust, the model, no MCP, the unobserved modes.
    assert!(
        find(&v, "facts", "about", "trust")["value"]
            .as_str()
            .unwrap()
            .contains("no folder trust")
    );
    assert_eq!(
        find(&v, "facts", "about", "model")["value"],
        "anthropic/opus"
    );
    assert!(
        find(&v, "facts", "about", "mcp")["value"]
            .as_str()
            .unwrap()
            .contains("no MCP")
    );
    let mode = find(&v, "facts", "about", "mode");
    assert_eq!(mode["basis"], "unknown");
    // Every item says how its state is known: inferred from source.
    for list in ["instructions", "skills", "hooks", "settings"] {
        for item in v[list].as_array().unwrap() {
            assert_eq!(item["basis"], "inferred", "{list}: {item}");
        }
    }

    // A nested repository does not stop the walk up.
    let nested = w.project.join("nested");
    let v = node
        .call(
            "harness_show_shape",
            json!({"dir": p(&nested), "harness": "pi"}),
        )
        .await
        .unwrap();
    assert_eq!(v["root"], p(&nested));
    assert_eq!(instruction(&v, &nested.join("AGENTS.md"))["load"], "start");
    assert_eq!(
        instruction(&v, &w.project.join("AGENTS.md"))["load"],
        "start"
    );

    node.stop().await;
    for d in [&w.home, &w.srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}
