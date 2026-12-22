//! What shapes a Grok Build agent, read from a scratch home and project:
//! folder trust gates the project together, and a grant in the
//! folder-trust store ungates it — but not a nested repository.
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
    let home = fresh_dir("ahjo-harness-grok-home");
    let srv = fresh_dir("ahjo-harness-grok-srv");
    let project = srv.join("proj");
    let dir = project.join("src");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    put(&project.join(".git/HEAD"), "ref: refs/heads/main\n");
    std::fs::create_dir_all(&dir).unwrap();
    // The user's own files.
    put(&home.join(".grok/AGENTS.md"), "Mine.\n");
    put(&home.join(".grok/rules/a.md"), "A home rule.\n");
    put(&home.join(".claude/CLAUDE.md"), "Claude mine.\n");
    put(
        &home.join(".grok/config.toml"),
        "[models]\ndefault = \"grok-4\"\n\n[env]\nTOKEN = \"wren\"\n\n\
         [mcp_servers.alpha]\ncommand = \"alpha-mcp\"\nenv = { KEY = \"wren\" }\n\n\
         [mcp_servers.beta]\nurl = \"https://example.invalid/mcp\"\nenabled = false\n",
    );
    put(
        &home.join(".grok/skills/userone/SKILL.md"),
        "---\nname: userone\ndescription: The user's.\n---\n",
    );
    put(
        &home.join(".grok/skills/shared/SKILL.md"),
        "---\nname: shared\ndescription: The user's shared.\n---\n",
    );
    put(
        &home.join(".grok/hooks/mine.json"),
        &json!({"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "mine"}]}]}})
            .to_string(),
    );
    // The project.
    put(&project.join("AGENTS.md"), "Project rules.\n");
    put(&project.join("CLAUDE.md"), "Project Claude rules.\n");
    put(&project.join("CLAUDE.local.md"), "Local rules.\n");
    put(&project.join(".gitignore"), "CLAUDE.local.md\n");
    put(&dir.join("AGENTS.md"), "Src rules.\n");
    put(&dir.join("deep/AGENTS.md"), "Deep rules.\n");
    put(
        &project.join(".grok/config.toml"),
        "[models]\ndefault = \"project-model\"\n\n\
         [mcp_servers.alpha]\ncommand = \"proj-alpha\"\n",
    );
    put(
        &project.join(".grok/skills/mine/SKILL.md"),
        "---\nname: mine\ndescription: The project's.\n---\n",
    );
    put(
        &project.join(".grok/skills/shared/SKILL.md"),
        "---\nname: shared\ndescription: The project's shared.\n---\n",
    );
    put(
        &project.join(".grok/hooks/guard.json"),
        &json!({"hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "guard"}]}]}})
            .to_string(),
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
async fn folder_trust_gates_the_project_together() {
    let w = world();
    let config = format!("[harness]\nhome = {:?}\npath = []\n", w.home);
    let node = Node::start(&[sessions::LISTING, ahjo_harness::LISTING], &config)
        .await
        .unwrap();
    let p = |path: &Path| path.to_string_lossy().into_owned();
    let shape = |dir: &Path| {
        let dir = p(dir);
        let node = &node;
        async move {
            node.call(
                "harness_show_shape",
                json!({"dir": dir, "harness": "grok-build"}),
            )
            .await
            .unwrap()
        }
    };

    // Untrusted: home loads, the project waits, and nothing planted
    // where a secret stands is shown.
    let v = shape(&w.dir).await;
    assert_eq!(v["harness"], "grok");
    assert_eq!(v["root"], p(&w.project));
    assert!(!v.to_string().contains("wren"), "{v:#}");
    assert_eq!(
        instruction(&v, &w.home.join(".grok/AGENTS.md"))["load"],
        "start"
    );
    assert_eq!(
        instruction(&v, &w.home.join(".grok/rules/a.md"))["load"],
        "start"
    );
    let project_rules = instruction(&v, &w.project.join("AGENTS.md"));
    assert_eq!(project_rules["load"], "off");
    assert_eq!(project_rules["basis"], "observed");
    assert!(
        project_rules["why"]
            .as_str()
            .unwrap()
            .contains("waits for folder trust")
    );
    assert_eq!(find(&v, "skills", "name", "mine")["load"], "off");
    let shared: Vec<&Value> = v["skills"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["name"] == "shared")
        .collect();
    assert_eq!(shared.len(), 2);
    assert!(
        shared
            .iter()
            .any(|s| s["origin"] == "user" && s["load"] == "start"),
        "the user's shared skill loads while the project's waits: {shared:#?}"
    );
    let guard = find(&v, "hooks", "run", "guard");
    assert_eq!(guard["on"], false);
    let mine = find(&v, "hooks", "run", "mine");
    assert_eq!(mine["on"], false);
    assert_eq!(mine["modes"], json!(["interactive"]));
    let alpha: Vec<&Value> = v["servers"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["name"] == "alpha")
        .collect();
    assert!(
        alpha
            .iter()
            .any(|s| s["origin"] == "user" && s["on"] == true),
        "{alpha:#?}"
    );
    assert!(
        alpha
            .iter()
            .any(|s| s["origin"] == "project" && s["on"] == false),
        "{alpha:#?}"
    );
    assert_eq!(find(&v, "servers", "name", "beta")["on"], false);
    // The project's models section does not load; the user's wins.
    let models: Vec<&Value> = v["settings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["key"] == "models.default")
        .collect();
    assert_eq!(models.len(), 2);
    assert!(
        models
            .iter()
            .any(|s| s["value"] == "grok-4" && s["overridden"] == false)
    );
    assert!(
        models
            .iter()
            .any(|s| s["value"] == "project-model" && s["overridden"] == true)
    );
    // Facts: trust, model, MCP, and the unobserved relay mode.
    assert_eq!(find(&v, "facts", "about", "trust")["value"], "not trusted");
    assert_eq!(find(&v, "facts", "about", "model")["value"], "grok-4");
    assert!(
        find(&v, "facts", "about", "mcp")["value"]
            .as_str()
            .unwrap()
            .contains("stdio")
    );
    let mode = find(&v, "facts", "about", "mode");
    assert_eq!(mode["basis"], "unknown");
    assert_eq!(mode["modes"], json!(["relay"]));
    // Every item says how its state is known.
    for list in ["instructions", "skills", "hooks", "settings", "servers"] {
        for item in v[list].as_array().unwrap() {
            assert!(item.get("basis").is_some(), "{list}: {item}");
        }
    }

    // A grant for the project ungates it, subfolder included.
    put(
        &w.home.join(".grok/trusted_folders.toml"),
        &format!(
            "[folders.{:?}]\ntrusted = true\ndecided_at = 1\n",
            p(&w.project)
        ),
    );
    let v = shape(&w.dir).await;
    assert_eq!(find(&v, "facts", "about", "trust")["value"], "trusted");
    let paths: Vec<&str> = v["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["path"].as_str().unwrap())
        .collect();
    let at = |path: &Path| paths.iter().position(|x| *x == p(path)).unwrap();
    assert!(
        at(&w.home.join(".grok/AGENTS.md")) < at(&w.project.join("CLAUDE.md")),
        "home before project: {paths:#?}"
    );
    assert!(
        at(&w.project.join("CLAUDE.md")) < at(&w.project.join("AGENTS.md")),
        "CLAUDE.md before AGENTS.md in a folder: {paths:#?}"
    );
    assert!(
        at(&w.project.join("AGENTS.md")) < at(&w.dir.join("AGENTS.md")),
        "root before the folder: {paths:#?}"
    );
    assert_eq!(
        instruction(&v, &w.project.join("CLAUDE.local.md"))["load"],
        "off",
        "gitignored"
    );
    assert_eq!(
        instruction(&v, &w.dir.join("deep/AGENTS.md"))["load"],
        "later"
    );
    assert_eq!(find(&v, "skills", "name", "mine")["load"], "start");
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
    assert_eq!(find(&v, "hooks", "run", "guard")["on"], true);
    assert_eq!(find(&v, "hooks", "run", "mine")["on"], true);
    let alpha: Vec<&Value> = v["servers"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["name"] == "alpha")
        .collect();
    assert!(
        alpha
            .iter()
            .any(|s| s["origin"] == "project" && s["on"] == true)
            && alpha
                .iter()
                .any(|s| s["origin"] == "user" && s["on"] == false),
        "{alpha:#?}"
    );

    // The grant does not cover a nested repository.
    let nested = w.project.join("nested");
    let v = shape(&nested).await;
    assert_eq!(v["root"], p(&nested));
    assert_eq!(find(&v, "facts", "about", "trust")["value"], "not trusted");
    assert_eq!(instruction(&v, &nested.join("AGENTS.md"))["load"], "off");

    node.stop().await;
    for d in [&w.home, &w.srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// Folder trust switched off in the user's config ungates the project
/// with no grant at all.
#[tokio::test(flavor = "multi_thread")]
async fn folder_trust_switched_off_ungates() {
    let w = world();
    put(
        &w.home.join(".grok/config.toml"),
        "[folder_trust]\nenabled = false\n",
    );
    let config = format!("[harness]\nhome = {:?}\npath = []\n", w.home);
    let node = Node::start(&[sessions::LISTING, ahjo_harness::LISTING], &config)
        .await
        .unwrap();
    let v = node
        .call(
            "harness_show_shape",
            json!({"dir": w.dir, "harness": "Grok Build"}),
        )
        .await
        .unwrap();
    assert_eq!(
        find(&v, "facts", "about", "trust")["value"],
        "folder trust off"
    );
    assert_eq!(
        instruction(&v, &w.project.join("AGENTS.md"))["load"],
        "start"
    );
    // No model is set anywhere it loads: said, not guessed.
    let model = find(&v, "facts", "about", "model");
    assert_eq!(model["basis"], "unknown");
    assert!(model.get("value").is_none());
    node.stop().await;
    for d in [&w.home, &w.srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}
