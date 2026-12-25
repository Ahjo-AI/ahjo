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
    assert_eq!(mine["on"], true);
    // An extension that is on carries no note, though it registers a
    // tool: a note there would read as needing the user.
    assert!(mine["note"].is_null(), "{mine}");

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

    // Facts: trust, the provider and model as two facts from their own
    // files, MCP, modes. Joined, the provider would ride on the
    // model's file into a chat that may not see the provider's.
    let provider = find(&v, "facts", "about", "provider");
    assert_eq!(provider["value"], "anthropic");
    assert_eq!(provider["from"], p(&agent.join("settings.json")));
    let model = find(&v, "facts", "about", "model");
    assert_eq!(model["value"], "opus");
    assert_eq!(model["from"], p(&w.dir.join(".pi/settings.json")));
    assert!(
        !model.to_string().contains("anthropic"),
        "the model fact carries no provider value: {model}"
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

/// An entry Pi refuses is off, and leaves the user's of its name on.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_pi_refuses_takes_no_place() {
    let w = world();
    let agent = w.home.join(".pi/agent");
    let mut bad = json!({
        "sse": {"type": "sse", "url": "https://example.invalid/mcp"},
        "camel": {"type": "streamableHttp", "url": "https://example.invalid/mcp"},
        "nourl": {"type": "http"},
        "args": {"command": "x", "args": "one"},
        "shown": {"command": "x", "exposure": "all"},
        "address": {"url": "not an address"},
        "port": {"url": "https://example.invalid:${PORT}/mcp"},
        "escape": {"url": "https://example%zz.invalid/mcp"},
        "sign": {"url": "https://example.invalid/mcp", "auth": {"provider": "p"}}
    });
    let names: Vec<String> = bad.as_object().unwrap().keys().cloned().collect();
    let mut mine: serde_json::Map<String, Value> = names
        .iter()
        .map(|name| (name.clone(), json!({"command": "mine"})))
        .collect();
    mine.insert("n-1".into(), json!({"command": "first"}));
    mine.insert("n_1".into(), json!({"command": "second"}));
    mine.insert(
        "signed".into(),
        json!({"url": "https://example.invalid/mcp", "auth": {"provider": "p"}}),
    );
    // What Pi 1.10.0's own `loadMcpConfig` took and refused of these.
    let taken = json!({
        "path-var": {"url": "https://example.invalid/${PORT}/mcp"},
        "host-var": {"url": "https://${HOST}/mcp"},
        "path-escape": {"url": "https://example.invalid/%zz"},
        "auth-v6": {"url": "http://[::1]:80/mcp", "auth": {"provider": "p"}},
        "auth-short": {"url": "http://127.1/mcp", "auth": {"provider": "p"}}
    });
    mine.extend(taken.as_object().unwrap().clone());
    mine.insert(
        "auth-plain".into(),
        json!({"url": "http://example.invalid/mcp", "auth": {"provider": "p"}}),
    );
    // What it took and refused of `oauth`.
    let oauth = |oauth: Value| json!({"url": "https://example.invalid/mcp", "oauth": oauth});
    let signs_in = [
        json!({}),
        json!({"clientId": "x", "clientRegistration": "dcr", "callbackPort": 8080.0}),
        json!({"callbackUrl": "http://localhost:9/x", "callbackPort": 9}),
        json!({"callbackUrl": "http://localhost:80/x#", "callbackPort": 9}),
        json!({"clientRegistration": "cimd", "callbackUrl": "http://127.0.0.1:5/callback"}),
        json!({"authServerMetadataUrl": "http://localhost/x"}),
    ];
    let not = [
        ("clientId", json!({"clientId": 7})),
        ("clientId", json!({"clientId": null})),
        ("clientSecret", json!({"clientSecret": 1})),
        ("scope", json!({"scope": ["a"]})),
        ("callbackPort", json!({"callbackPort": 0})),
        ("callbackPort", json!({"callbackPort": "8080"})),
        ("callbackPort", json!({"callbackPort": 80.5})),
        ("callbackPort", json!({"callbackPort": 65536})),
        ("callbackUrl", json!({"callbackUrl": "https://localhost/x"})),
        (
            "callbackUrl",
            json!({"callbackUrl": "http://localhost/x?a"}),
        ),
        (
            "callbackUrl",
            json!({"callbackUrl": "http://localhost:9/x", "callbackPort": 8}),
        ),
        ("clientName", json!({"clientName": " "})),
        ("clientRegistration", json!({"clientRegistration": "x"})),
        (
            "clientRegistration",
            json!({"clientRegistration": "cimd", "clientId": "x"}),
        ),
        (
            "clientRegistration",
            json!({"clientRegistration": "cimd", "callbackUrl": "http://[::1]/callback"}),
        ),
        (
            "authServerMetadataUrl",
            json!({"authServerMetadataUrl": "http://example.invalid/x"}),
        ),
    ];
    for (n, taken) in signs_in.iter().enumerate() {
        mine.insert(format!("oauth{n}"), oauth(taken.clone()));
    }
    for (n, (_, refused)) in not.iter().enumerate() {
        mine.insert(format!("bad-oauth{n}"), oauth(refused.clone()));
    }
    // Refused ones with a token in the address.
    let telling = [
        "https://example.invalid:${PORT}/t0ken/mcp?key=t0ken",
        "https://me:t0ken@example%zz.invalid/mcp",
        "ftp://example.invalid/mcp?key=t0ken",
        "not an address t0ken",
        "example.invalid/mcp?key=t0ken",
    ];
    for (n, url) in telling.iter().enumerate() {
        mine.insert(format!("telling{n}"), json!({"url": url}));
    }
    mine.insert("off-1".into(), json!({"command": "x", "enabled": false}));
    mine.insert("off_1".into(), json!({"command": "y"}));
    mine.insert("quiet-1".into(), json!({"command": "x"}));
    bad["quiet-1"] = json!({"enabled": false});
    bad["quiet_1"] = json!({"command": "y"});
    put(
        &agent.join("mcp.json"),
        &json!({"mcpServers": mine}).to_string(),
    );
    put(
        &w.project.join(".pi/mcp.json"),
        &json!({"mcpServers": bad}).to_string(),
    );
    let trusted = json!({canon(&w.project): true}).to_string();
    put(&agent.join("trust.json"), &trusted);
    let node = start(&w.home).await;
    let v = shape(&node, &w.project).await;
    let servers = v["servers"].as_array().unwrap();
    let on = |name: &str, origin: &str| {
        let mut all = servers.iter();
        let found = all.find(|s| s["name"] == name && s["origin"] == origin);
        let found = found.unwrap_or_else(|| panic!("no {name}: {servers:#?}"));
        assert!(found["on"] == true || found["why"].is_string(), "{found}");
        found["on"] == true
    };
    for name in &names {
        assert!(
            on(name, "user") && !on(name, "project"),
            "{name}: {servers:#?}"
        );
    }
    assert!(on("signed", "user"));
    assert!(on("n-1", "user") && !on("n_1", "user"));
    for name in taken.as_object().unwrap().keys() {
        assert!(on(name, "user"), "{name}: {servers:#?}");
    }
    assert!(!on("auth-plain", "user"));
    for (n, taken) in signs_in.iter().enumerate() {
        assert!(on(&format!("oauth{n}"), "user"), "{taken}");
    }
    for (n, (key, refused)) in not.iter().enumerate() {
        let name = format!("bad-oauth{n}");
        assert!(!on(&name, "user"), "{refused}");
        let why = find(&v, "servers", "name", &name)["why"].to_string();
        assert!(why.contains(&format!("oauth.{key} in ")), "{why}");
    }
    for (n, url) in telling.iter().enumerate() {
        assert!(!on(&format!("telling{n}"), "user"), "{url}");
    }
    assert!(!v.to_string().contains("t0ken"), "{servers:#?}");
    // A server that is switched off keeps its name.
    for (name, origin, first) in [
        ("off_1", "user", "off-1"),
        ("quiet_1", "project", "quiet-1"),
    ] {
        assert!(!on(name, origin) && !on(first, "user"), "{name}");
        let why = find(&v, "servers", "name", name)["why"].to_string();
        assert!(why.contains(&format!("the same to Pi as {first}")), "{why}");
    }

    // A saved decision that is none stops Pi itself.
    for broken in ["{", r#"{"/x": "yes"}"#] {
        put(&agent.join("trust.json"), broken);
        let v = shape(&node, &w.project).await;
        let notes = v["notes"].to_string();
        assert!(notes.contains("Pi stops with an error here"), "{notes}");
    }
    node.stop().await;
    for d in [&w.home, &w.srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// In a package's manifest braces alone make no pattern, and `./` is left
/// out of the path shown.
#[tokio::test(flavor = "multi_thread")]
async fn a_manifests_plain_path_is_taken_as_written() {
    let w = world();
    let package = w.srv.join("pkg");
    let text = |name: &str| format!("---\nname: {name}\ndescription: d\n---\n");
    put(&package.join("{a,b}/braces/SKILL.md"), &text("braces"));
    put(&package.join("a/not/SKILL.md"), &text("not"));
    put(&package.join("more/dotted/SKILL.md"), &text("dotted"));
    let manifest = json!({"name": "p", "pi": {"skills": ["{a,b}", "./more"]}});
    put(&package.join("package.json"), &manifest.to_string());
    put(
        &w.home.join(".pi/agent/settings.json"),
        &json!({"packages": [package]}).to_string(),
    );
    let node = start(&w.home).await;
    let v = shape(&node, &w.dir).await;
    let all = v["skills"].as_array().unwrap();
    let names: Vec<&str> = all.iter().filter_map(|s| s["name"].as_str()).collect();
    assert!(
        names.contains(&"braces") && !names.contains(&"not"),
        "{names:?}"
    );
    let dotted = skill(&v, "dotted")["path"].as_str().unwrap();
    assert!(
        !dotted.contains("/./") && dotted.ends_with("pkg/more/dotted/SKILL.md"),
        "{dotted}"
    );
    node.stop().await;
    for d in [&w.home, &w.srv] {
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
    // The override name wins in the main checkout and loads beside the
    // worktree's own file: only a main file of the same name as the
    // worktree's is left out, and here the names differ. The agent
    // file linked above the project and the ancestor file are
    // distinct, each once.
    assert_eq!(
        instruction(&v, &worktree.join("AGENTS.md"))["load"],
        "start"
    );
    assert_eq!(
        instruction(&v, &repo.join("AGENTS.override.md"))["load"],
        "start"
    );
    assert_eq!(instruction(&v, &repo.join("AGENTS.md"))["load"], "off");
    // Started in the main checkout, the override name is read and
    // AGENTS.md is off.
    let v = shape(&node, &repo).await;
    assert_eq!(
        instruction(&v, &repo.join("AGENTS.override.md"))["load"],
        "start"
    );
    assert_eq!(instruction(&v, &repo.join("AGENTS.md"))["load"], "off");
    // A subfolder's link to that off file loads: only a file that
    // loads is recorded as seen.
    std::fs::create_dir_all(repo.join("sub")).unwrap();
    std::os::unix::fs::symlink(repo.join("AGENTS.md"), repo.join("sub/AGENTS.md")).unwrap();
    let v = shape(&node, &repo.join("sub")).await;
    assert_eq!(
        instruction(&v, &repo.join("sub/AGENTS.md"))["load"],
        "start"
    );
    assert_eq!(instruction(&v, &repo.join("AGENTS.md"))["load"], "off");
    assert_eq!(
        instruction(&v, &repo.join("AGENTS.override.md"))["load"],
        "start"
    );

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

/// What a package gives: a manifest naming only some kinds, globs and
/// exclusions in it, `autoload: false`, a project selection over the
/// user's package, and one package under two versions (M8).
#[tokio::test(flavor = "multi_thread")]
async fn package_manifest_and_autoload() {
    let home = fresh_dir("ahjo-harness-pi-pkg2-home");
    let srv = fresh_dir("ahjo-harness-pi-pkg2-srv");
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
    let put_ext = |path: &Path| {
        put(
            path,
            "export default (pi) => { pi.on(\"input\", () => {}); };\n",
        );
    };
    // A manifest naming only extensions: the skills folder gives
    // nothing.
    put(
        &srv.join("manifest-only/package.json"),
        &json!({"pi": {"extensions": ["extensions/a.ts"]}}).to_string(),
    );
    put_ext(&srv.join("manifest-only/extensions/a.ts"));
    put_skill(&srv.join("manifest-only/skills/askill"), "askill", "A.");
    // A manifest with globs and exclusions.
    put(
        &srv.join("manifest-glob/package.json"),
        &json!({"pi": {
            "skills": ["skills/*", "!skills/bad"],
            "extensions": ["extensions/*.ts", "!extensions/bad.ts"]
        }})
        .to_string(),
    );
    put_skill(&srv.join("manifest-glob/skills/good"), "good", "Good.");
    put_skill(&srv.join("manifest-glob/skills/bad"), "bad", "Bad.");
    put_ext(&srv.join("manifest-glob/extensions/good.ts"));
    put_ext(&srv.join("manifest-glob/extensions/bad.ts"));
    // A skills folder and a root index, no manifest: no index.
    put_skill(&srv.join("skills-and-index/skills/cskill"), "cskill", "C.");
    put_ext(&srv.join("skills-and-index/index.ts"));
    // `autoload: false` with one skill named.
    put_skill(&srv.join("autoload-pkg/skills/q"), "q", "Q.");
    put_skill(&srv.join("autoload-pkg/skills/r"), "r", "R.");
    put_ext(&srv.join("autoload-pkg/extensions/d.ts"));
    // The user's package, selected from by the project.
    put_skill(
        &agent.join("npm/node_modules/upkg/skills/uskill"),
        "uskill",
        "User.",
    );
    put_ext(&agent.join("npm/node_modules/upkg/extensions/u.ts"));
    // One package under two versions, the project's copy installed.
    put_skill(
        &agent.join("npm/node_modules/vpkg/skills/vskill"),
        "vskill",
        "User v.",
    );
    put_skill(
        &project.join(".pi/npm/node_modules/vpkg/skills/vskill"),
        "vskill",
        "Project v.",
    );
    // One-file packages: the entry's filter does not switch them off.
    put_ext(&srv.join("one-file.ts"));
    put_ext(&srv.join("project-file.ts"));
    put(
        &agent.join("settings.json"),
        &json!({"packages": [
            srv.join("manifest-only").to_string_lossy(),
            srv.join("manifest-glob").to_string_lossy(),
            srv.join("skills-and-index").to_string_lossy(),
            {"source": srv.join("autoload-pkg").to_string_lossy(),
             "autoload": false, "skills": ["+skills/q"]},
            {"source": srv.join("one-file.ts").to_string_lossy(),
             "autoload": false},
            "npm:upkg@1.0.0",
            "npm:vpkg@1.0.0"
        ]})
        .to_string(),
    );
    put(
        &project.join(".pi/settings.json"),
        &json!({"packages": [
            {"source": "npm:upkg", "autoload": false, "skills": ["+skills/uskill"]},
            {"source": srv.join("project-file.ts").to_string_lossy(),
             "autoload": false, "extensions": ["-project-file.ts"]},
            "npm:vpkg"
        ]})
        .to_string(),
    );
    put(
        &agent.join("trust.json"),
        &json!({canon(&project): true}).to_string(),
    );
    let node = start(&home).await;
    let v = shape(&node, &project).await;
    let has_skill = |name: &str| {
        v["skills"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == name)
    };
    let hook = |ends: &str| {
        v["hooks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|h| h["run"].as_str().unwrap().ends_with(ends))
            .collect::<Vec<_>>()
    };
    assert_eq!(hook("manifest-only/extensions/a.ts")[0]["on"], true);
    assert!(
        !has_skill("askill"),
        "the manifest names no skills: {:#}",
        v["skills"]
    );
    assert_eq!(skill(&v, "good")["load"], "start");
    assert_eq!(skill(&v, "bad")["load"], "off");
    assert!(
        skill(&v, "bad")["why"]
            .as_str()
            .unwrap()
            .contains("package.json"),
        "{}",
        skill(&v, "bad")
    );
    assert_eq!(hook("manifest-glob/extensions/good.ts")[0]["on"], true);
    assert_eq!(hook("manifest-glob/extensions/bad.ts")[0]["on"], false);
    assert_eq!(skill(&v, "cskill")["load"], "start");
    assert!(
        hook("skills-and-index/index.ts").is_empty(),
        "a skills folder means no root index: {:#}",
        v["hooks"]
    );
    // A one-file package loads whatever its entry says.
    let one = hook("one-file.ts");
    assert_eq!(one.len(), 1, "{one:#?}");
    assert_eq!(one[0]["on"], true, "{}", one[0]);
    let project_one = hook("project-file.ts");
    assert_eq!(project_one.len(), 1, "{project_one:#?}");
    assert_eq!(project_one[0]["on"], true, "{}", project_one[0]);
    assert_eq!(skill(&v, "q")["load"], "start");
    assert_eq!(skill(&v, "r")["load"], "off");
    assert_eq!(hook("autoload-pkg/extensions/d.ts")[0]["on"], false);
    // The project's selection does not switch the user's package off,
    // and is not reported as not installed.
    let u = hook("upkg/extensions/u.ts");
    assert_eq!(u.len(), 1, "{u:#?}");
    assert_eq!(u[0]["on"], true);
    assert_eq!(skill(&v, "uskill")["load"], "start");
    assert!(
        !v["notes"].to_string().contains("upkg"),
        "no false not-installed note: {:#}",
        v["notes"]
    );
    // Two versions are one package, the project's.
    let vskills: Vec<&Value> = v["skills"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["name"] == "vskill")
        .collect();
    assert_eq!(vskills.len(), 1, "{vskills:#?}");
    assert_eq!(vskills[0]["description"], "Project v.");
    assert_eq!(vskills[0]["load"], "start");
    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// Context files in a submodule and a worktree, a linked agent file
/// winning its folder, and a user's skill linked to the project's own
/// in an untrusted project (M5, M6).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn context_submodule_worktree_and_links() {
    let home = fresh_dir("ahjo-harness-pi-ctx2-home");
    let srv = fresh_dir("ahjo-harness-pi-ctx2-srv");
    let agent = home.join(".pi/agent");
    std::fs::create_dir_all(&agent).unwrap();
    // The agent file links to a parent folder's AGENTS.md, beside a
    // CLAUDE.md there.
    put(&srv.join("parent/AGENTS.md"), "Parent.\n");
    put(&srv.join("parent/CLAUDE.md"), "Parent Claude.\n");
    std::os::unix::fs::symlink(srv.join("parent/AGENTS.md"), agent.join("AGENTS.md")).unwrap();
    std::fs::create_dir_all(srv.join("parent/proj")).unwrap();
    // A submodule: the outer repository's file loads too.
    let outer = srv.join("outer");
    std::fs::create_dir_all(outer.join(".git/modules/sub")).unwrap();
    put(&outer.join(".git/HEAD"), "ref: refs/heads/main\n");
    put(&outer.join("AGENTS.md"), "Outer.\n");
    let sub = outer.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    put(
        &sub.join(".git"),
        &format!("gitdir: {}\n", outer.join(".git/modules/sub").display()),
    );
    put(&sub.join("AGENTS.md"), "Sub.\n");
    put(
        &sub.join(".pi/skills/foo/SKILL.md"),
        "---\nname: foo\ndescription: Foo.\n---\n",
    );
    std::fs::create_dir_all(home.join(".agents/skills")).unwrap();
    std::os::unix::fs::symlink(sub.join(".pi/skills/foo"), home.join(".agents/skills/foo"))
        .unwrap();
    // A worktree inside its repository.
    let main = srv.join("main");
    std::fs::create_dir_all(main.join(".git/worktrees/wt")).unwrap();
    put(&main.join(".git/HEAD"), "ref: refs/heads/main\n");
    put(&main.join("AGENTS.md"), "Main.\n");
    put(&main.join("CLAUDE.md"), "Main Claude.\n");
    let wt = main.join("wt");
    std::fs::create_dir_all(&wt).unwrap();
    put(
        &wt.join(".git"),
        &format!("gitdir: {}\n", main.join(".git/worktrees/wt").display()),
    );
    put(&wt.join("AGENTS.md"), "Worktree.\n");

    let node = start(&home).await;
    let v = shape(&node, &srv.join("parent/proj")).await;
    assert_eq!(instruction(&v, &agent.join("AGENTS.md"))["load"], "start");
    assert_eq!(
        instruction(&v, &srv.join("parent/CLAUDE.md"))["load"],
        "off",
        "the linked file still wins its folder: {:#}",
        v["instructions"]
    );
    let v = shape(&node, &sub).await;
    assert_eq!(instruction(&v, &outer.join("AGENTS.md"))["load"], "start");
    assert_eq!(instruction(&v, &sub.join("AGENTS.md"))["load"], "start");
    let foo: Vec<&Value> = v["skills"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["name"] == "foo")
        .collect();
    assert_eq!(foo.len(), 1, "{foo:#?}");
    assert_eq!(foo[0]["origin"], "user");
    assert_eq!(foo[0]["load"], "start");
    let v = shape(&node, &wt).await;
    assert_eq!(instruction(&v, &wt.join("AGENTS.md"))["load"], "start");
    let main_agents = instruction(&v, &main.join("AGENTS.md"));
    assert_eq!(main_agents["load"], "off");
    assert!(
        main_agents["why"]
            .as_str()
            .unwrap()
            .contains(wt.join("AGENTS.md").to_string_lossy().as_ref()),
        "{main_agents}"
    );
    assert_eq!(instruction(&v, &main.join("CLAUDE.md"))["load"], "off");
    // With no context file of its own, the worktree reads the main
    // checkout's.
    std::fs::remove_file(wt.join("AGENTS.md")).unwrap();
    let v = shape(&node, &wt).await;
    assert_eq!(instruction(&v, &main.join("AGENTS.md"))["load"], "start");
    // A worktree file linked to the main checkout's loads, though the
    // main one is shown off: only a file that loads is seen.
    std::os::unix::fs::symlink(main.join("AGENTS.md"), wt.join("AGENTS.md")).unwrap();
    let v = shape(&node, &wt).await;
    assert_eq!(instruction(&v, &wt.join("AGENTS.md"))["load"], "start");
    assert_eq!(instruction(&v, &main.join("AGENTS.md"))["load"], "off");
    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// Settings patterns as Pi matches them, loose skill files, the mode
/// fact under `defaultProjectTrust: always`, and a refused MCP
/// override.
#[tokio::test(flavor = "multi_thread")]
async fn patterns_loose_skills_and_mode() {
    let home = fresh_dir("ahjo-harness-pi-pat-home");
    let srv = fresh_dir("ahjo-harness-pi-pat-srv");
    let project = srv.join("proj");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    put(&project.join(".git/HEAD"), "ref: refs/heads/main\n");
    let agent = home.join(".pi/agent");
    for name in ["x", "y", "z"] {
        put(
            &project.join(format!(".pi/skills/{name}/SKILL.md")),
            &format!("---\nname: {name}\ndescription: {name}.\n---\n"),
        );
    }
    put(
        &project.join(".agents/skills/top.md"),
        "---\nname: top\ndescription: Top.\n---\n",
    );
    put(
        &project.join(".agents/skills/group/loose.md"),
        "---\ndescription: Loose.\n---\n",
    );
    put(
        &agent.join("settings.json"),
        &json!({"defaultProjectTrust": "always"}).to_string(),
    );
    put(
        &project.join(".pi/settings.json"),
        &json!({"skills": ["-x", "-./skills/y", "!skills/{z,w}"]}).to_string(),
    );
    put(
        &agent.join("mcp.json"),
        &json!({"mcpServers": {"s": {"command": "s-mcp"}}}).to_string(),
    );
    put(
        &project.join(".pi/mcp.json"),
        &json!({"mcpServers": {"s": {"enabled": false, "env": {"K": "v"}}}}).to_string(),
    );
    let node = start(&home).await;
    let v = shape(&node, &project).await;
    assert_eq!(skill(&v, "x")["load"], "start", "a bare -x does nothing");
    assert_eq!(skill(&v, "y")["load"], "off", "-./skills/y is exact");
    assert_eq!(skill(&v, "z")["load"], "off", "braces in a pattern");
    assert!(
        !v["skills"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "top"),
        "a loose file directly in .agents/skills is no skill: {:#}",
        v["skills"]
    );
    assert_eq!(
        skill(&v, "group")["load"],
        "start",
        "named after its folder"
    );
    let mode = find(&v, "facts", "about", "mode");
    assert!(
        mode["value"].as_str().unwrap().contains("\"always\""),
        "{mode}"
    );
    let s = find(&v, "servers", "name", "s");
    assert_eq!(s["on"], true, "the override is refused whole: {s}");
    assert!(
        v["notes"].to_string().contains("refused"),
        "{:#}",
        v["notes"]
    );
    // A saved "no" wins over `always`, and the mode fact says so
    // rather than contradicting the trust fact.
    put(
        &agent.join("trust.json"),
        &json!({canon(&project): false}).to_string(),
    );
    let v = shape(&node, &project).await;
    assert_eq!(find(&v, "facts", "about", "trust")["value"], "not trusted");
    let mode = find(&v, "facts", "about", "mode");
    assert!(
        !mode["value"]
            .as_str()
            .unwrap()
            .contains("load in every mode"),
        "{mode}"
    );
    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// What a project switches off stays off: the first entry for a file
/// wins, on or off, as `pi config --local` writes it, and an
/// `autoload: false` entry enters only what its patterns name. A
/// manifest glob may start with `./`, and a `pi` key that only
/// describes its package is no manifest.
#[tokio::test(flavor = "multi_thread")]
async fn switched_off_glob_and_described_packages() {
    let home = fresh_dir("ahjo-harness-pi-off-home");
    let srv = fresh_dir("ahjo-harness-pi-off-srv");
    let project = srv.join("proj");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    put(&project.join(".git/HEAD"), "ref: refs/heads/main\n");
    let agent = home.join(".pi/agent");
    let put_skill = |folder: &Path, name: &str| {
        put(
            &folder.join("SKILL.md"),
            &format!("---\nname: {name}\ndescription: {name}.\n---\n"),
        );
    };
    let put_ext = |path: &Path| {
        put(
            path,
            "export default (pi) => { pi.on(\"input\", () => {}); };\n",
        );
    };
    // The user's skill and extension, switched off for this project.
    put_skill(&agent.join("skills/switched"), "switched");
    put_ext(&agent.join("extensions/switched.ts"));
    // The user's package, partly switched off for this project.
    let foo = agent.join("npm/node_modules/foo");
    put_skill(&foo.join("skills/foo"), "foo");
    put_skill(&foo.join("skills/kept"), "kept");
    put_ext(&foo.join("extensions/foo.ts"));
    put_ext(&foo.join("extensions/kept.ts"));
    // A manifest whose globs start with `./`; its `!./` exclusion
    // excludes nothing in Pi.
    put(
        &srv.join("globpkg/package.json"),
        &json!({"pi": {
            "skills": ["./skills/*", "!./skills/bad"],
            "extensions": ["./extensions/*.ts"]
        }})
        .to_string(),
    );
    put_skill(&srv.join("globpkg/skills/good"), "good");
    put_skill(&srv.join("globpkg/skills/bad"), "bad");
    put_ext(&srv.join("globpkg/extensions/g.ts"));
    // A `pi` key that only describes the package: the convention
    // folders give, and a lone `index.ts` loads.
    put(
        &srv.join("described/package.json"),
        &json!({"pi": {"image": "x.png", "video": "x.mp4", "changelogPath": "CHANGELOG.md"}})
            .to_string(),
    );
    put_skill(&srv.join("described/skills/dskill"), "dskill");
    put_ext(&srv.join("described/extensions/d.ts"));
    put(&srv.join("described/prompts/d.md"), "A prompt.\n");
    put(
        &srv.join("described-index/package.json"),
        &json!({"pi": {"image": "x.png"}}).to_string(),
    );
    put_ext(&srv.join("described-index/index.ts"));
    put(
        &agent.join("settings.json"),
        &json!({"packages": [
            "npm:foo",
            srv.join("globpkg").to_string_lossy(),
            srv.join("described").to_string_lossy(),
            srv.join("described-index").to_string_lossy()
        ]})
        .to_string(),
    );
    let user_skill = agent.join("skills/switched/SKILL.md");
    let user_ext = agent.join("extensions/switched.ts");
    put(
        &project.join(".pi/settings.json"),
        &json!({
            "skills": [
                user_skill.to_string_lossy(),
                format!("-{}", user_skill.to_string_lossy())
            ],
            "extensions": [
                user_ext.to_string_lossy(),
                format!("-{}", user_ext.to_string_lossy())
            ],
            "packages": [
                {"source": "npm:foo", "autoload": false,
                 "skills": ["-skills/foo"], "extensions": ["-extensions/foo.ts"]}
            ]
        })
        .to_string(),
    );
    put(
        &agent.join("trust.json"),
        &json!({canon(&project): true}).to_string(),
    );
    let node = start(&home).await;
    let v = shape(&node, &project).await;
    let hook = |ends: &str| {
        v["hooks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|h| h["run"].as_str().unwrap().ends_with(ends))
            .collect::<Vec<_>>()
    };
    let project_settings = project.join(".pi/settings.json");
    let project_settings = project_settings.to_string_lossy();
    // Case A: the project's `-` entries win over the user's folders.
    let switched: Vec<&Value> = v["skills"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["name"] == "switched")
        .collect();
    assert_eq!(switched.len(), 1, "{switched:#?}");
    assert_eq!(switched[0]["load"], "off", "{}", switched[0]);
    assert!(
        switched[0]["why"]
            .as_str()
            .unwrap()
            .contains(project_settings.as_ref()),
        "{}",
        switched[0]
    );
    let switched_ext = hook("extensions/switched.ts");
    assert_eq!(switched_ext.len(), 1, "{switched_ext:#?}");
    assert_eq!(switched_ext[0]["on"], false, "{}", switched_ext[0]);
    assert!(
        switched_ext[0]["note"]
            .as_str()
            .unwrap()
            .contains(project_settings.as_ref()),
        "{}",
        switched_ext[0]
    );
    // Case B: the named files are off, the rest of the user's package
    // still loads.
    assert_eq!(skill(&v, "foo")["load"], "off");
    assert!(
        skill(&v, "foo")["why"]
            .as_str()
            .unwrap()
            .contains(project_settings.as_ref()),
        "{}",
        skill(&v, "foo")
    );
    assert_eq!(skill(&v, "kept")["load"], "start");
    let foo_ext = hook("foo/extensions/foo.ts");
    assert_eq!(foo_ext.len(), 1, "{foo_ext:#?}");
    assert_eq!(foo_ext[0]["on"], false, "{}", foo_ext[0]);
    let kept_ext = hook("foo/extensions/kept.ts");
    assert_eq!(kept_ext.len(), 1, "{kept_ext:#?}");
    assert_eq!(kept_ext[0]["on"], true, "{}", kept_ext[0]);
    // `./` globs find their files; `!./skills/bad` excludes nothing.
    assert_eq!(skill(&v, "good")["load"], "start");
    assert_eq!(skill(&v, "bad")["load"], "start");
    assert_eq!(hook("globpkg/extensions/g.ts")[0]["on"], true);
    // A describing `pi` key: folders and the lone index load.
    assert_eq!(skill(&v, "dskill")["load"], "start");
    assert_eq!(hook("described/extensions/d.ts")[0]["on"], true);
    assert_eq!(hook("described-index/index.ts")[0]["on"], true);
    assert!(
        v["notes"]
            .to_string()
            .contains("1 of 1 prompt template(s) load"),
        "{:#}",
        v["notes"]
    );
    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// A skill from a `~` path in the user's settings, switched off with
/// `pi config`: Pi writes the `-../../` line beside it, measured from
/// the agent folder, and does not load the skill. The same for an
/// extension and a prompt, and for `-~/...` and `!~/...` written by
/// hand; a `+../../` line forces a skill back in over a `!` exclusion.
/// A pattern ending in a slash matches nothing, and `**` skips a name
/// that starts with a dot.
#[tokio::test(flavor = "multi_thread")]
async fn switched_off_from_a_tilde_path() {
    let home = fresh_dir("ahjo-harness-pi-tilde-home");
    let srv = fresh_dir("ahjo-harness-pi-tilde-srv");
    let project = srv.join("proj");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    put(&project.join(".git/HEAD"), "ref: refs/heads/main\n");
    let agent = home.join(".pi/agent");
    for name in [
        "c1", "c2", "c3", "c4", "c5", "c6", "c7", "c8", "c9", "c10", "c11", "b", "d1",
    ] {
        put(
            &home.join(format!(".claude/skills/{name}/SKILL.md")),
            &format!("---\nname: {name}\ndescription: {name}.\n---\n"),
        );
    }
    for name in ["off", "on"] {
        put(
            &home.join(format!("ext/{name}.ts")),
            "export default (pi) => { pi.on(\"input\", () => {}); };\n",
        );
    }
    put(&home.join("pr/p.md"), "A prompt.\n");
    put(
        &agent.join("settings.json"),
        &json!({
            "skills": [
                "~/.claude/skills",
                "-../../.claude/skills/c1/SKILL.md",
                "-~/.claude/skills/c2",
                "!../../.claude/skills/c3/**",
                "+../../.claude/skills/c3/SKILL.md",
                // A trailing slash matches nothing in Pi, `~` and
                // absolute alike, for `-`, `!` and `+`; an absolute
                // glob collapses only `//` and `x/..`, so a `.`
                // segment in it matches nothing either.
                "-~/.claude/skills/c4/",
                "!~/.claude/skills/c5/",
                format!("-{}/.claude/skills/c6/", home.display()),
                format!("-{}/.claude/skills/c7", home.display()),
                "!~/.claude/skills/c8/**",
                "+~/.claude/skills/c8/",
                format!("!{}//.claude/skills/c9/**", home.display()),
                format!("!{}/x/../.claude/skills/c10/**", home.display()),
                format!("!{}/./.claude/skills/c11/**", home.display()),
                // `*` and `**` skip names that start with a dot, so
                // this excludes nothing under `~/.claude/skills`; a
                // segment written with its dot still matches.
                "!**/b/**",
                "!**/.claude/skills/d1/**"
            ],
            "extensions": ["~/ext", "-../../ext/off.ts"],
            "prompts": ["~/pr", "!~/pr/p.md"]
        })
        .to_string(),
    );
    let node = start(&home).await;
    let v = shape(&node, &project).await;
    let settings = agent.join("settings.json");
    let settings = settings.to_string_lossy();
    assert_eq!(skill(&v, "c1")["load"], "off", "{}", skill(&v, "c1"));
    assert!(
        skill(&v, "c1")["why"]
            .as_str()
            .unwrap()
            .contains(settings.as_ref()),
        "{}",
        skill(&v, "c1")
    );
    assert_eq!(skill(&v, "c2")["load"], "off", "{}", skill(&v, "c2"));
    assert_eq!(skill(&v, "c3")["load"], "start", "{}", skill(&v, "c3"));
    for (name, load) in [
        ("c4", "start"),
        ("c5", "start"),
        ("c6", "start"),
        ("c7", "off"),
        ("c8", "off"),
        ("c9", "off"),
        ("c10", "off"),
        ("c11", "start"),
        ("b", "start"),
        ("d1", "off"),
    ] {
        assert_eq!(skill(&v, name)["load"], load, "{name}: {}", skill(&v, name));
    }
    let hook = |ends: &str| {
        v["hooks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|h| h["run"].as_str().unwrap().ends_with(ends))
            .collect::<Vec<_>>()
    };
    let off = hook("ext/off.ts");
    assert_eq!(off.len(), 1, "{off:#?}");
    assert_eq!(off[0]["on"], false, "{}", off[0]);
    assert_eq!(hook("ext/on.ts")[0]["on"], true);
    assert!(
        v["notes"]
            .to_string()
            .contains("0 of 1 prompt template(s) load"),
        "{:#}",
        v["notes"]
    );
    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// Pi 1.10.0 parses a skill's front matter as YAML and loads no skill when it
/// is none, by a real request: a colon in a plain description is enough.
#[tokio::test(flavor = "multi_thread")]
async fn a_skill_whose_front_matter_is_no_yaml_is_off_and_says_why() {
    let w = world();
    let skills = w.home.join(".pi/agent/skills");
    for (name, description) in [
        ("colon", "Use when: a thing"),
        ("quoted", "\"Use when: a thing\""),
        ("folded", ">\n  Use when: a thing"),
        ("time", "Use at 10:30"),
    ] {
        let text = format!("---\nname: {name}-skill\ndescription: {description}\n---\nText.\n");
        put(&skills.join(name).join("SKILL.md"), &text);
    }
    let marked = "\u{feff}---\nname: marked-skill\ndescription: With a mark.\n---\n";
    put(&skills.join("marked/SKILL.md"), marked);
    // Too long to be taken apart here; what Pi makes of it is not known.
    let long = format!("---\nname: long-skill\n{}\n---\n", "? ".repeat(1 << 16));
    put(&skills.join("long/SKILL.md"), &long);
    // Another by the refused one's name keeps it.
    let twin = w.home.join(".agents/skills/colon/SKILL.md");
    put(&twin, "---\nname: colon-skill\ndescription: Good.\n---\n");
    // No skill at all: a loose file that does not read as one.
    put(
        &skills.join("loose.md"),
        "---\ndescription: Use when: a\n---\n",
    );
    let node = start(&w.home).await;
    let v = shape(&node, &w.dir).await;
    let skill = |path: &Path| {
        let all = v["skills"].as_array().unwrap();
        let found = all.iter().find(|s| s["path"] == *path.to_string_lossy());
        found.cloned().unwrap_or(Value::Null)
    };
    let refused = skill(&skills.join("colon/SKILL.md"));
    assert_eq!(refused["name"], "colon-skill");
    assert_eq!(refused["load"], "off", "{refused:#}");
    assert!(refused["why"].as_str().unwrap().contains("YAML"));
    let long = skill(&skills.join("long/SKILL.md"));
    assert_eq!(
        (&long["load"], &long["basis"]),
        (&json!("off"), &json!("unknown"))
    );
    assert!(long["why"].as_str().unwrap().contains("over 64 KB"));
    for name in ["quoted", "folded", "time", "marked"] {
        let good = skill(&skills.join(name).join("SKILL.md"));
        assert_eq!(good["name"], format!("{name}-skill"));
        assert_eq!(good["load"], "start", "{good:#}");
    }
    assert_eq!(skill(&twin)["load"], "start");
    assert!(skill(&skills.join("loose.md")).is_null());
    node.stop().await;
    for d in [&w.home, &w.srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}
