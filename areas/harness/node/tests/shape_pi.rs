//! What shapes a Pi agent, read from a scratch home and project:
//! project trust gates `.pi/` and `.agents/skills` but not context
//! files, and extensions are its hooks.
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

async fn start(home: &Path) -> Node {
    let config = format!("[harness]\nhome = {:?}\npath = []\n", home);
    Node::start(&[sessions::LISTING, ahjo_harness::LISTING], &config)
        .await
        .unwrap()
}

async fn shape(node: &Node, dir: &Path) -> Value {
    node.call(
        "harness_show_shape",
        json!({"dir": dir.to_string_lossy(), "harness": "pi"}),
    )
    .await
    .unwrap()
}

fn skill<'a>(v: &'a Value, name: &str) -> &'a Value {
    find(v, "skills", "name", name)
}

fn canon(path: &Path) -> String {
    path.canonicalize().unwrap().to_string_lossy().into_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn pi_asks_for_trust_and_reads_every_ancestor() {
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
    // No saved decision: interactive asks, headless and relay load no
    // project files. Context files load regardless, the agent
    // folder's SYSTEM.md stands, and the model is the user's saved
    // default, not the project's.
    let trust = find(&v, "facts", "about", "trust");
    assert!(
        trust["value"]
            .as_str()
            .unwrap()
            .contains("no saved decision"),
        "{trust}"
    );
    assert_eq!(trust["basis"], "unknown");
    let mine = find(&v, "skills", "name", "mine");
    assert_eq!(mine["load"], "off");
    assert_eq!(mine["modes"], json!(["headless", "relay"]));
    assert!(
        mine["why"].as_str().unwrap().contains("trust.json"),
        "{mine}"
    );
    assert_eq!(
        instruction(&v, &w.project.join("AGENTS.md"))["load"],
        "start"
    );
    assert_eq!(instruction(&v, &w.dir.join(".pi/SYSTEM.md"))["load"], "off");
    assert_eq!(instruction(&v, &agent.join("SYSTEM.md"))["load"], "start");
    assert_eq!(find(&v, "skills", "name", "userone")["load"], "start");
    assert_eq!(find(&v, "hooks", "event", "tool_call")["on"], false);
    assert_eq!(
        find(&v, "facts", "about", "model")["value"],
        "anthropic/sonnet"
    );
    // Every file read is listed.
    let files: Vec<&str> = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    for planted in [
        agent.join("settings.json"),
        w.dir.join(".pi/settings.json"),
        agent.join("trust.json"),
        agent.join("mcp.json"),
        w.dir.join(".pi/mcp.json"),
    ] {
        assert!(
            files.contains(&p(&planted).as_str()),
            "{planted:?} in {files:#?}"
        );
    }

    // A saved decision for the project trusts the folder under it.
    put(
        &agent.join("trust.json"),
        &json!({w.project.canonicalize().unwrap().to_string_lossy().as_ref(): true}).to_string(),
    );
    let v = node
        .call(
            "harness_show_shape",
            json!({"dir": p(&w.dir), "harness": "pi"}),
        )
        .await
        .unwrap();
    assert_eq!(find(&v, "facts", "about", "trust")["value"], "trusted");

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

    // Facts: trust, the model naming both files it joins, MCP, modes.
    let model = find(&v, "facts", "about", "model");
    assert_eq!(model["value"], "anthropic/opus");
    assert!(
        model["why"]
            .as_str()
            .unwrap()
            .contains(&p(&agent.join("settings.json")))
            && model["why"]
                .as_str()
                .unwrap()
                .contains(&p(&w.dir.join(".pi/settings.json"))),
        "{model}"
    );
    assert!(
        find(&v, "facts", "about", "mcp")["value"]
            .as_str()
            .unwrap()
            .contains("mcp.json")
    );
    let mode = find(&v, "facts", "about", "mode");
    assert_eq!(mode["basis"], "inferred");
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

/// Saved decisions, `defaultProjectTrust`, and MCP servers replaced,
/// overridden and switched off.
#[tokio::test(flavor = "multi_thread")]
async fn trust_decisions_and_mcp_servers() {
    let home = fresh_dir("ahjo-harness-pi-trust-home");
    let srv = fresh_dir("ahjo-harness-pi-trust-srv");
    let project = srv.join("proj");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    put(&project.join(".git/HEAD"), "ref: refs/heads/main\n");
    let agent = home.join(".pi/agent");
    put(
        &agent.join("mcp.json"),
        &json!({"mcpServers": {
            "alpha": {"command": "user-alpha"},
            "beta": {"command": "user-beta"},
            "gamma": {"command": "user-gamma"}
        }})
        .to_string(),
    );
    put(
        &project.join(".pi/mcp.json"),
        &json!({"mcpServers": {
            "alpha": {"command": "proj-alpha"},
            "beta": {"enabled": false},
            "delta": {"exposure": "direct"}
        }})
        .to_string(),
    );
    put(
        &project.join(".pi/skills/one/SKILL.md"),
        "---\nname: one\ndescription: One.\n---\n",
    );
    let node = start(&home).await;
    let server = |v: &Value, name: &str, run: &str| {
        v["servers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == name && s["run"] == run)
            .unwrap_or_else(|| panic!("no server {name}/{run}: {:#}", v["servers"]))
            .clone()
    };

    // A saved `false` for the folder beats a saved `true` above it;
    // the project's servers wait and the user's run.
    put(
        &agent.join("trust.json"),
        &json!({canon(&srv): true, canon(&project): false}).to_string(),
    );
    let v = shape(&node, &project).await;
    assert_eq!(find(&v, "facts", "about", "trust")["value"], "not trusted");
    assert_eq!(skill(&v, "one")["load"], "off");
    assert_eq!(server(&v, "alpha", "user-alpha")["on"], true);
    assert_eq!(server(&v, "alpha", "proj-alpha")["on"], false);

    // Trusted: the project entry replaces alpha, the override switches
    // beta off, and an override with nothing to change is off.
    put(
        &agent.join("trust.json"),
        &json!({canon(&project): true}).to_string(),
    );
    let v = shape(&node, &project).await;
    assert_eq!(server(&v, "alpha", "proj-alpha")["on"], true);
    assert_eq!(server(&v, "alpha", "user-alpha")["on"], false);
    let beta = server(&v, "beta", "user-beta");
    assert_eq!(beta["on"], false);
    assert!(beta["why"].as_str().unwrap().contains("mcp.json"), "{beta}");
    assert_eq!(server(&v, "gamma", "user-gamma")["on"], true);
    assert_eq!(
        v["servers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == "delta")
            .unwrap()["on"],
        false
    );

    // `-builtin:mcp` switches all of MCP off, naming its file.
    put(
        &agent.join("settings.json"),
        &json!({"extensions": ["-builtin:mcp"]}).to_string(),
    );
    let v = shape(&node, &project).await;
    assert!(
        v["servers"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["on"] == false),
        "{:#}",
        v["servers"]
    );
    assert!(
        find(&v, "facts", "about", "mcp")["value"]
            .as_str()
            .unwrap()
            .contains("switched off"),
        "{:#}",
        v["facts"]
    );

    // A user extension handling project_trust can decide first: the
    // trust state is then unknown from files, and the note names it.
    put(
        &agent.join("extensions/trust.ts"),
        "export default (pi) => { pi.on(\"project_trust\", () => {}); };\n",
    );
    let v = shape(&node, &project).await;
    assert_eq!(find(&v, "facts", "about", "trust")["basis"], "unknown");
    assert!(
        v["notes"].to_string().contains("trust.ts"),
        "{:#}",
        v["notes"]
    );
    std::fs::remove_file(agent.join("extensions/trust.ts")).unwrap();
    // `sessionDir` is read before trust resolves.
    put(
        &project.join(".pi/settings.json"),
        &json!({"sessionDir": "sessions", "theme": "dark"}).to_string(),
    );
    put(
        &agent.join("trust.json"),
        &json!({canon(&project): false}).to_string(),
    );
    let v = shape(&node, &project).await;
    let session_dir = v["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "sessionDir")
        .unwrap();
    assert!(session_dir["why"].is_null(), "{session_dir}");
    std::fs::remove_file(project.join(".pi/settings.json")).unwrap();

    // `defaultProjectTrust` decides with no saved decision.
    std::fs::remove_file(agent.join("trust.json")).unwrap();
    put(
        &agent.join("settings.json"),
        &json!({"defaultProjectTrust": "always"}).to_string(),
    );
    assert_eq!(
        find(&shape(&node, &project).await, "facts", "about", "trust")["value"],
        "trusted"
    );
    put(
        &agent.join("settings.json"),
        &json!({"defaultProjectTrust": "never"}).to_string(),
    );
    assert_eq!(
        find(&shape(&node, &project).await, "facts", "about", "trust")["value"],
        "not trusted"
    );
    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// Pi's order of precedence, and its settings patterns: a skill's
/// folder matches, `+`/`-` are exact, `.agents` patterns measure from
/// `.agents`, and a glob entry filters the plain entries.
#[tokio::test(flavor = "multi_thread")]
async fn order_and_patterns() {
    let home = fresh_dir("ahjo-harness-pi-order-home");
    let srv = fresh_dir("ahjo-harness-pi-order-srv");
    let project = srv.join("proj");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    put(&project.join(".git/HEAD"), "ref: refs/heads/main\n");
    let agent = home.join(".pi/agent");
    let put_skill = |folder: &Path, name: &str, description: &str| {
        put(
            &folder.join("SKILL.md"),
            &format!("---\nname: {name}\ndescription: {description}\n---\n"),
        );
    };
    // `same` in every place: project settings entry, project folder,
    // user settings entry, user folder, package.
    put_skill(&srv.join("lib/same"), "same", "Project settings.");
    put_skill(&project.join(".pi/skills/same"), "same", "Project folder.");
    put_skill(&srv.join("ulib/same"), "same", "User settings.");
    put_skill(&agent.join("skills/same"), "same", "User folder.");
    put_skill(
        &agent.join("npm/node_modules/pkg/skills/same"),
        "same",
        "Package.",
    );
    // Pattern cases in the project folder.
    for name in ["a", "b", "c"] {
        put_skill(
            &project.join(format!(".pi/skills/{name}")),
            name,
            "Pattern case.",
        );
    }
    put_skill(&project.join(".agents/skills/ag1"), "ag1", "Agents.");
    put_skill(
        &project.join(".agents/skills/group/tool"),
        "tool",
        "Nested md.",
    );
    // A `.md` in a subfolder of `.agents/skills` is a skill; one with
    // no description outside `SKILL.md` is not.
    put(
        &project.join(".agents/skills/group/loose.md"),
        "---\nname: loose\ndescription: Loose.\n---\n",
    );
    put(&project.join(".pi/skills/README.md"), "# Read me\n");
    put_skill(&project.join(".pi/skills/ignored"), "ignored", "Ignored.");
    put(&project.join(".pi/skills/.gitignore"), "ignored/\n");
    // A glob filter over a plain entry, and an exact `-` that is not.
    put_skill(&srv.join("ulib/l1"), "l1", "Filtered in.");
    put_skill(&srv.join("ulib/l2"), "l2", "Filtered out.");
    put(
        &agent.join("extensions/x2.ts"),
        "export default () => {};\n",
    );
    put(
        &agent.join("settings.json"),
        &json!({
            "skills": [srv.join("ulib").to_string_lossy(), "*l1*"],
            "extensions": ["-extensions/x2*"],
            "packages": ["npm:pkg"]
        })
        .to_string(),
    );
    put(
        &project.join(".pi/settings.json"),
        &json!({"skills": [
            srv.join("lib/same").to_string_lossy(),
            "-skills/a",
            "!b",
            "!skills/c",
            "-skills/ag1/SKILL.md"
        ]})
        .to_string(),
    );
    put(
        &agent.join("trust.json"),
        &json!({canon(&project): true}).to_string(),
    );
    let node = start(&home).await;
    let v = shape(&node, &project).await;
    let same: Vec<&Value> = v["skills"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["name"] == "same")
        .collect();
    assert!(
        same.iter()
            .any(|s| s["description"] == "Project settings." && s["load"] == "start")
            && same.iter().filter(|s| s["load"] == "start").count() == 1,
        "{same:#?}"
    );
    for name in ["a", "b", "c", "ag1", "l2"] {
        let s = skill(&v, name);
        assert_eq!(s["load"], "off", "{name}: {s}");
        assert!(
            s["why"].as_str().unwrap().contains("settings.json"),
            "{name} names its settings file: {s}"
        );
    }
    assert_eq!(skill(&v, "l1")["load"], "start");
    assert_eq!(skill(&v, "loose")["load"], "start");
    assert!(
        !v["skills"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "skills" || s["name"] == "ignored"),
        "no README skill, no ignored skill: {:#}",
        v["skills"]
    );
    assert!(
        v["hooks"].as_array().unwrap().iter().any(|h| h["run"]
            .as_str()
            .unwrap()
            .ends_with("x2.ts")
            && h["on"] == true),
        "`-extensions/x2*` is exact and does nothing: {:#}",
        v["hooks"]
    );
    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// The package forms of the review table.
#[tokio::test(flavor = "multi_thread")]
async fn package_forms() {
    let home = fresh_dir("ahjo-harness-pi-pkg-home");
    let srv = fresh_dir("ahjo-harness-pi-pkg-srv");
    let project = srv.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let agent = home.join(".pi/agent");
    let put_skill = |folder: &Path, name: &str| {
        put(
            &folder.join("SKILL.md"),
            &format!("---\nname: {name}\ndescription: {name}.\n---\n"),
        );
    };
    put_skill(&agent.join("npm/node_modules/foo/skills/foo"), "foo");
    put_skill(&agent.join("npm/node_modules/@sc/bar/skills/bar"), "bar");
    put_skill(&agent.join("git/github.com/u/p/skills/gitp"), "gitp");
    put(
        &srv.join("single.ts"),
        "export default (pi) => { pi.on(\"input\", () => {}); };\n",
    );
    put(
        &srv.join("only-index/index.ts"),
        "export default (pi) => { pi.on(\"input\", () => {}); };\n",
    );
    put_skill(&srv.join("filtered/skills/filt"), "filt");
    put(
        &srv.join("filtered/extensions/filt.ts"),
        "export default (pi) => { pi.on(\"input\", () => {}); };\n",
    );
    put(
        &agent.join("settings.json"),
        &json!({"packages": [
            "npm:foo@1.2.3",
            "npm:@sc/bar",
            "git:github.com/u/p",
            srv.join("single.ts").to_string_lossy(),
            srv.join("only-index").to_string_lossy(),
            {"source": srv.join("filtered").to_string_lossy(), "skills": [], "extensions": ["!*"]},
            "npm:not-installed"
        ]})
        .to_string(),
    );
    let node = start(&home).await;
    let v = shape(&node, &project).await;
    for name in ["foo", "bar", "gitp"] {
        assert_eq!(skill(&v, name)["load"], "start", "{name}");
    }
    assert_eq!(skill(&v, "filt")["load"], "off");
    let runs: Vec<&str> = v["hooks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["run"].as_str().unwrap())
        .collect();
    assert!(runs.iter().any(|r| r.ends_with("single.ts")), "{runs:#?}");
    assert!(
        runs.iter().any(|r| r.ends_with("only-index/index.ts")),
        "{runs:#?}"
    );
    assert!(
        v["hooks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|h| h["run"].as_str().unwrap().ends_with("filt.ts"))
            .all(|h| h["on"] == false),
        "the package filter switches its extension off"
    );
    let notes = v["notes"].to_string();
    assert!(
        notes.contains("npm:not-installed") && notes.contains("settings.json"),
        "a package not installed is named with its settings file: {notes}"
    );
    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// Context files: the override name, one file by real path, and the
/// worktree shadow. Settings: nested leaves, lists that both apply,
/// and a model that is not decided.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn context_and_settings() {
    let home = fresh_dir("ahjo-harness-pi-ctx-home");
    let srv = fresh_dir("ahjo-harness-pi-ctx-srv");
    let repo = srv.join("repo");
    std::fs::create_dir_all(repo.join(".git/worktrees/wt")).unwrap();
    put(&repo.join(".git/HEAD"), "ref: refs/heads/main\n");
    put(&repo.join("AGENTS.md"), "Main checkout.\n");
    put(&repo.join("AGENTS.override.md"), "Override.\n");
    let worktree = repo.join("wt");
    std::fs::create_dir_all(&worktree).unwrap();
    put(
        &worktree.join(".git"),
        &format!("gitdir: {}\n", repo.join(".git/worktrees/wt").display()),
    );
    put(&worktree.join("AGENTS.md"), "Worktree.\n");
    let agent = home.join(".pi/agent");
    std::fs::create_dir_all(&agent).unwrap();
    std::os::unix::fs::symlink(srv.join("shared.md"), agent.join("AGENTS.md")).unwrap();
    put(&srv.join("shared.md"), "Shared.\n");
    put(&srv.join("AGENTS.md"), "Ancestor.\n");
    put(
        &agent.join("settings.json"),
        &json!({
            "defaultModel": "sonnet",
            "retry": {"provider": {"timeoutMs": 5, "maxRetries": 2}},
            "skills": [],
            "defaultTools": ["read", "bash"]
        })
        .to_string(),
    );
    put(
        &worktree.join(".pi/settings.json"),
        &json!({
            "retry": {"provider": {"timeoutMs": 9}},
            "skills": [],
            "defaultTools": ["-bash"]
        })
        .to_string(),
    );
    put(
        &agent.join("trust.json"),
        &json!({canon(&worktree): true}).to_string(),
    );
    let node = start(&home).await;
    let v = shape(&node, &worktree).await;
    // The override name wins in the main checkout, which the worktree
    // then shadows entirely; the agent file linked above the project
    // and the ancestor file are distinct, each once.
    assert_eq!(
        instruction(&v, &worktree.join("AGENTS.md"))["load"],
        "start"
    );
    for absent in [repo.join("AGENTS.md"), repo.join("AGENTS.override.md")] {
        assert!(
            !v["instructions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["path"] == absent.to_string_lossy().as_ref()),
            "{absent:?} is shadowed: {:#}",
            v["instructions"]
        );
    }
    // Started in the main checkout, the override name is read and
    // AGENTS.md is off.
    let v = shape(&node, &repo).await;
    assert_eq!(
        instruction(&v, &repo.join("AGENTS.override.md"))["load"],
        "start"
    );
    assert_eq!(instruction(&v, &repo.join("AGENTS.md"))["load"], "off");

    let v = shape(&node, &worktree).await;
    let setting = |key: &str, value: Value| {
        v["settings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["key"] == key && s["value"] == value)
            .unwrap_or_else(|| panic!("no setting {key}={value}: {:#}", v["settings"]))
            .clone()
    };
    assert_eq!(
        setting("retry.provider.timeoutMs", json!(5))["overridden"],
        true
    );
    assert_eq!(
        setting("retry.provider.maxRetries", json!(2))["overridden"],
        false
    );
    assert!(
        v["settings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["key"] == "skills")
            .all(|s| s["overridden"] == false),
        "both skills lists apply"
    );
    assert_eq!(
        setting("defaultTools", json!(["read", "bash"]))["overridden"],
        false,
        "a project -bash is added to the user's list"
    );
    // defaultModel alone decides no model.
    let model = find(&v, "facts", "about", "model");
    assert_eq!(model["basis"], "unknown");
    assert!(model.get("value").is_none(), "{model}");
    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// A folder where only the user's own files apply, and a settings file
/// that cannot be read is noted.
#[tokio::test(flavor = "multi_thread")]
async fn only_the_users_files_apply() {
    let home = fresh_dir("ahjo-harness-pi-user-home");
    let srv = fresh_dir("ahjo-harness-pi-user-srv");
    let plain = srv.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let agent = home.join(".pi/agent");
    put(&agent.join("AGENTS.md"), "Mine.\n");
    put(
        &agent.join("skills/one/SKILL.md"),
        "---\nname: one\ndescription: One.\n---\n",
    );
    put(&agent.join("settings.json"), "not json");
    let node = start(&home).await;
    let v = shape(&node, &plain).await;
    assert!(
        find(&v, "facts", "about", "trust")["value"]
            .as_str()
            .unwrap()
            .contains("nothing here needs trust")
    );
    for list in ["instructions", "skills", "hooks", "servers"] {
        for item in v[list].as_array().unwrap() {
            assert_ne!(item["origin"], "project", "{list}: {item}");
        }
    }
    assert_eq!(skill(&v, "one")["load"], "start");
    assert!(
        v["notes"].to_string().contains("settings.json")
            && v["notes"].to_string().contains("does not read as"),
        "{:#}",
        v["notes"]
    );
    // The old object form of a resource list is converted on reading.
    put(
        &agent.join("extra-skills/two/SKILL.md"),
        "---\nname: two\ndescription: Two.\n---\n",
    );
    put(
        &agent.join("settings.json"),
        &json!({"skills": {"customDirectories": ["extra-skills"]}}).to_string(),
    );
    let v = shape(&node, &plain).await;
    assert_eq!(skill(&v, "two")["load"], "start");
    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}
