//! What shapes an agent, read from a scratch home and project the way each
//! harness reads them, and changed through the node's commands.
use ahjo_harness_contract::shape::HARNESSES;
use ahjo_node_kit::{NodeClient, NodeError};
use ahjo_testkit::{fresh_dir, node::Node, sessions};
use axum::http::{Method, StatusCode};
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

/// A home and a tree: `<srv>/AGENTS.md` above a repository `<srv>/proj`
/// with its own files, and a folder `src` inside it.
fn world() -> World {
    let home = fresh_dir("ahjo-harness-shape-home");
    let srv = fresh_dir("ahjo-harness-shape-srv");
    let project = srv.join("proj");
    let dir = project.join("src");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    put(&project.join(".git/HEAD"), "ref: refs/heads/main\n");
    std::fs::create_dir_all(&dir).unwrap();
    put(&srv.join("AGENTS.md"), "Shared rules.\n");
    put(
        &project.join("AGENTS.md"),
        "Project rules. See @docs/more.md\n",
    );
    put(&project.join("docs/more.md"), "More.\n");
    put(&dir.join("sub/AGENTS.md"), "Deeper.\n");
    // Claude Code
    put(&home.join(".claude/CLAUDE.md"), "Mine.\n");
    put(
        &home.join(".claude/settings.json"),
        &json!({
            "model": "opus",
            "permissions": {"deny": ["WebFetch"]},
            "skillOverrides": {"quiet": "off"},
            "hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "guard"}]}]}
        })
        .to_string(),
    );
    put(
        &dir.join(".claude/settings.json"),
        &json!({"model": "sonnet"}).to_string(),
    );
    put(
        &home.join(".claude/skills/handoff/SKILL.md"),
        "---\nname: handoff\ndescription: Leave a handoff.\n---\n",
    );
    put(
        &home.join(".claude/skills/quiet/SKILL.md"),
        "---\nname: quiet\ndescription: Off.\n---\n",
    );
    put(
        &project.join(".claude/skills/handoff/SKILL.md"),
        "---\nname: handoff\ndescription: The project's.\n---\n",
    );
    let key: String = project
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    put(
        &home
            .join(".claude/projects")
            .join(key)
            .join("memory/MEMORY.md"),
        "- a memory\n",
    );
    put(
        &home.join(".claude.json"),
        &json!({
            "mcpServers": {"calendar": {"command": "calendar-mcp"}},
            "projects": {project.to_string_lossy(): {"enabledMcpjsonServers": ["beds"]}}
        })
        .to_string(),
    );
    put(
        &project.join(".mcp.json"),
        &json!({"mcpServers": {"beds": {"command": "beds-mcp"}, "weather": {"url": "https://example.invalid/mcp"}}})
            .to_string(),
    );
    // Codex
    put(&home.join(".codex/AGENTS.md"), "Codex mine.\n");
    put(
        &home.join(".codex/config.toml"),
        &format!(
            "# kept\nmodel = \"gpt\"\n\n[projects.{:?}]\ntrust_level = \"trusted\"\n",
            project.to_string_lossy()
        ),
    );
    put(
        &home.join(".codex/hooks.json"),
        &json!({"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "first"}, {"type": "command", "command": "second"}]}]}})
            .to_string(),
    );
    put(
        &home.join(".agents/skills/tidy/SKILL.md"),
        "---\nname: tidy\ndescription: Tidy.\n---\n",
    );
    put(
        &home.join(".agents/skills/shelf/old/SKILL.md"),
        "---\nname: old\ndescription: Benched.\n---\n",
    );
    put(
        &project.join(".agents/skills/local/SKILL.md"),
        "---\nname: local\ndescription: Here.\n---\n",
    );
    World {
        home,
        srv,
        project,
        dir,
    }
}

fn paths(v: &Value, list: &str) -> Vec<(String, String, String)> {
    v[list]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["path"].as_str().unwrap_or_default().to_owned(),
                i["origin"].as_str().unwrap().to_owned(),
                i["load"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn each_harness_reads_its_own_files_in_its_own_order() {
    let w = world();
    let config = format!("[harness]\nhome = {:?}\npath = []\n", w.home);
    let node = Node::start(&[sessions::LISTING, ahjo_harness::LISTING], &config)
        .await
        .unwrap();
    let p = |path: &Path| path.to_string_lossy().into_owned();

    let claude = node
        .call(
            "harness_show_shape",
            json!({"dir": p(&w.dir), "harness": "claude"}),
        )
        .await
        .unwrap();
    let got = paths(&claude, "instructions");
    let want = [
        (p(&w.home.join(".claude/CLAUDE.md")), "user", "start"),
        (p(&w.srv.join("AGENTS.md")), "ancestor", "start"),
        (p(&w.project.join("AGENTS.md")), "project", "start"),
        (p(&w.project.join("docs/more.md")), "import", "start"),
    ];
    for (i, (path, origin, load)) in want.iter().enumerate() {
        assert_eq!(
            (&got[i].0, got[i].1.as_str(), got[i].2.as_str()),
            (path, *origin, *load),
            "{got:#?}"
        );
    }
    assert!(got.contains(&(
        p(&w.dir.join("sub/AGENTS.md")),
        "project".into(),
        "later".into()
    )));
    assert!(
        got.iter()
            .any(|(path, o, l)| path.ends_with("memory/MEMORY.md")
                && o == "memory"
                && l == "start")
    );
    // The nearer settings file wins the model; the user's is overridden.
    let model: Vec<(&str, bool)> = claude["settings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["key"] == "model")
        .map(|s| {
            (
                s["value"].as_str().unwrap(),
                s["overridden"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(model, [("opus", true), ("sonnet", false)]);
    // The user's skill wins over the project's of the same name; a skill
    // switched off is said to be.
    let skills = paths(&claude, "skills");
    assert!(skills.contains(&(
        p(&w.home.join(".claude/skills/handoff/SKILL.md")),
        "user".into(),
        "start".into()
    )));
    assert!(skills.contains(&(
        p(&w.project.join(".claude/skills/handoff/SKILL.md")),
        "project".into(),
        "off".into()
    )));
    assert!(skills.contains(&(
        p(&w.home.join(".claude/skills/quiet/SKILL.md")),
        "user".into(),
        "off".into()
    )));
    assert_eq!(claude["hooks"][0]["event"], "PreToolUse");
    let servers: Vec<(&str, &str)> = claude["servers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["name"].as_str().unwrap(), s["why"].as_str().unwrap_or("")))
        .collect();
    assert_eq!(
        servers,
        [
            ("calendar", ""),
            ("beds", ""),
            ("weather", "asks before its first use")
        ],
        "approved at Claude Code's prompt, the project's server needs no asking"
    );

    // A project under the home folder: the user's own file is theirs,
    // once, and is no CLAUDE.md above the project that would hide its
    // AGENTS.md.
    let under = w.home.join("work/garden");
    put(&under.join("AGENTS.md"), "Garden.\n");
    let at_home = node
        .call(
            "harness_show_shape",
            json!({"dir": p(&under), "harness": "claude"}),
        )
        .await
        .unwrap();
    let got = paths(&at_home, "instructions");
    let mine = p(&w.home.join(".claude/CLAUDE.md"));
    assert_eq!(
        got.iter().filter(|(path, ..)| *path == mine).count(),
        1,
        "{got:#?}"
    );
    assert!(
        got.contains(&(
            p(&under.join("AGENTS.md")),
            "ancestor".into(),
            "start".into()
        )) || got.contains(&(
            p(&under.join("AGENTS.md")),
            "project".into(),
            "start".into()
        )),
        "{got:#?}"
    );
    assert_eq!(claude["hooks"][0]["matcher"], "Bash");
    assert_eq!(claude["hooks"][0]["run"], "guard");

    let codex = node
        .call(
            "harness_show_shape",
            json!({"dir": p(&w.dir), "harness": "codex"}),
        )
        .await
        .unwrap();
    let got = paths(&codex, "instructions");
    assert_eq!(
        got,
        [
            (
                p(&w.home.join(".codex/AGENTS.md")),
                "user".into(),
                "start".into()
            ),
            (
                p(&w.project.join("AGENTS.md")),
                "project".into(),
                "start".into()
            ),
        ],
        "Codex reads no folder above the project, and no import"
    );
    let names: Vec<&str> = codex["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"tidy") && names.contains(&"old") && names.contains(&"local"),
        "{names:?}"
    );
    assert!(!names.contains(&"handoff"));
    let hooks: Vec<(&str, bool)> = codex["hooks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| (h["run"].as_str().unwrap(), h["on"].as_bool().unwrap()))
        .collect();
    assert_eq!(hooks, [("first", true), ("second", true)]);
    assert!(
        codex["hooks"][0]["note"]
            .as_str()
            .unwrap()
            .contains("not trusted")
    );
    node.stop().await;
    for d in [&w.home, &w.srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// Each was seen in the lists of Codex 0.179.0's own app server.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn codex_skills_and_a_projects_hooks_are_those_codex_lists() {
    let w = world();
    let skills = w.home.join(".agents/skills");
    let put_skill = |name: &str, text: &str| put(&skills.join(name).join("SKILL.md"), text);
    put_skill("bare", "---\nname: bare\n---\n");
    put_skill("plain", "No front matter.\n");
    let long = "n".repeat(65);
    put_skill("long", &format!("---\nname: {long}\ndescription: d\n---\n"));
    put_skill("named", "---\ndescription: d\n---\n");
    let kept = w.srv.join("kept/linked");
    put(
        &kept.join("SKILL.md"),
        "---\nname: linked\ndescription: d\n---\n",
    );
    std::os::unix::fs::symlink(&kept, skills.join("linked")).unwrap();
    std::fs::create_dir_all(skills.join("file")).unwrap();
    std::os::unix::fs::symlink(kept.join("SKILL.md"), skills.join("file/SKILL.md")).unwrap();
    let alone = w.srv.join("kept/alone.md");
    put(&alone, "---\nname: alone\ndescription: d\n---\n");
    std::fs::create_dir_all(skills.join("alone")).unwrap();
    std::os::unix::fs::symlink(&alone, skills.join("alone/SKILL.md")).unwrap();
    let bundled = w.home.join(".codex/skills/.system");
    put(
        &bundled.join("good/SKILL.md"),
        "---\nname: good\ndescription: d\n---\n",
    );
    put(&bundled.join("odd/SKILL.md"), "---\nname: odd\n---\n");
    // Asked for by name: Codex's own setting says so, and Claude's does not.
    let waits = "policy:\n  allow_implicit_invocation: false\n";
    for folder in [
        skills.join("asked"),
        skills.join("again"),
        bundled.join("own"),
    ] {
        let name = folder.file_name().unwrap().to_string_lossy().into_owned();
        let text = format!("---\nname: {name}\ndescription: d\n---\n");
        put(&folder.join("SKILL.md"), &text);
        put(&folder.join("agents/openai.yaml"), waits);
    }
    put_skill(
        "claudes",
        "---\nname: claudes\ndescription: d\ndisable-model-invocation: true\n---\n",
    );
    let config = w.home.join(".codex/config.toml");
    let mut text = std::fs::read_to_string(&config).unwrap();
    for on in [false, true] {
        text += &format!("\n[[skills.config]]\nname = \"again\"\nenabled = {on}\n");
    }
    put(&config, &text);
    put(
        &w.project.join(".codex/hooks.json"),
        &json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "theirs"}]}]}})
            .to_string(),
    );
    std::fs::remove_file(w.home.join(".codex/AGENTS.md")).unwrap();
    put(&w.home.join(".codex/AGENTS.override.md"), "\n");
    let node = started(&w).await;
    let ask = json!({"dir": w.project, "harness": "codex"});
    let v = node.call("harness_show_shape", ask).await.unwrap();
    let load = |folder: &str| {
        let path = skills.join(folder).join("SKILL.md");
        let mut all = v["skills"].as_array().unwrap().iter();
        let found = all.find(|s| s["path"] == *path.to_string_lossy()).unwrap();
        assert_eq!(
            found["load"] != "start",
            found["why"].is_string(),
            "{found}"
        );
        found["load"].as_str().unwrap()
    };
    for (folder, stands) in [
        ("tidy", "start"),
        ("named", "start"),
        ("linked", "start"),
        ("alone", "off"),
        ("bare", "off"),
        ("plain", "off"),
        ("long", "off"),
        ("asked", "later"),
        ("again", "later"),
        ("claudes", "start"),
    ] {
        assert_eq!(load(folder), stands, "{folder}");
    }
    let why = |name: &str| {
        let found = v["skills"].as_array().unwrap().iter();
        let mut found = found.filter(|s| s["name"] == name);
        found.next().unwrap()["why"].as_str().unwrap().to_owned()
    };
    for name in ["asked", "again", "own"] {
        assert_eq!(why(name), "only when asked for by name");
    }
    assert_eq!(why("good"), "comes with Codex");
    assert!(why("odd").contains("no description"), "{}", why("odd"));
    let hooks = v["hooks"].as_array().unwrap();
    assert!(hooks.iter().any(|h| h["run"] == "theirs"), "{hooks:#?}");
    assert_eq!(v["instructions"][0]["why"], "blank");
    ended(node, &w).await;
}

/// Kept out of Claude Code's prompt by the skill itself or by a setting.
#[tokio::test(flavor = "multi_thread")]
async fn a_claude_skill_asked_for_by_name_loads_later() {
    let w = world();
    let skills = w.home.join(".claude/skills");
    for (name, more) in [("shy", "disable-model-invocation: true\n"), ("mine", "")] {
        let text = format!("---\nname: {name}\ndescription: d\n{more}---\n");
        put(&skills.join(name).join("SKILL.md"), &text);
    }
    put(
        &skills.join("late/SKILL.md"),
        "---\nname: late\ndescription: d\ndisable-model-invocation: True # mine\n---\n",
    );
    let settings = json!({"skillOverrides": {
        "mine": "user-invocable-only",
        "handoff": "user-invocable-only"
    }});
    put(&w.home.join(".claude/settings.json"), &settings.to_string());
    let node = started(&w).await;
    let ask = json!({"dir": w.project, "harness": "claude"});
    let v = node.call("harness_show_shape", ask).await.unwrap();
    let all = v["skills"].as_array().unwrap().iter();
    let stands: Vec<_> = all
        .map(|s| {
            let text = |key: &str| s[key].as_str().unwrap_or_default();
            (text("name"), text("load"), text("why"))
        })
        .collect();
    let by_name = "only when asked for by name";
    for name in ["shy", "late"] {
        assert!(stands.contains(&(name, "later", by_name)), "{stands:?}");
    }
    for name in ["mine", "handoff"] {
        let is = |s: &&(&str, &str, &str)| s.0 == name && s.1 == "later";
        let found = stands.iter().find(is);
        assert!(
            found.is_some_and(|s| s.2.starts_with(by_name)),
            "{stands:?}"
        );
    }
    // One that another takes the place of stays off.
    let shadowed = |s: &&(&str, &str, &str)| s.1 == "off" && s.2.starts_with("shadowed");
    assert_eq!(stands.iter().filter(shadowed).count(), 1, "{stands:?}");
    // A search gives it by its whole name alone, and it is read by that name.
    for (query, found) in [
        ("d", json!([])),
        (
            "mine",
            json!([{"name": "mine", "description": "d",
                    "when": "only when the user asks for it by name"}]),
        ),
    ] {
        let ask = json!({"dir": w.project, "query": query});
        let v = node.call("skill_search", ask).await.unwrap();
        let mut all = v["skills"].as_array().unwrap().clone();
        all.retain(|s| ["mine", "shy", "late"].contains(&s["name"].as_str().unwrap()));
        assert_eq!(json!(all), found, "{query}");
    }
    let ask = json!({"dir": w.project, "name": "mine"});
    assert_eq!(node.call("skill_read", ask).await.unwrap()["name"], "mine");
    ended(node, &w).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn edits_land_in_the_file_they_came_from() {
    let w = world();
    let config = format!("[harness]\nhome = {:?}\npath = []\n", w.home);
    let node = Node::start(&[sessions::LISTING, ahjo_harness::LISTING], &config)
        .await
        .unwrap();
    let p = |path: &Path| path.to_string_lossy().into_owned();
    let settings = p(&w.home.join(".claude/settings.json"));

    // A file is written whole, through its link, only over the version read.
    let target = w.home.join("AGENTS.md");
    put(&target, "Linked.\n");
    std::fs::remove_file(w.home.join(".claude/CLAUDE.md")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, w.home.join(".claude/CLAUDE.md")).unwrap();
    #[cfg(not(unix))]
    put(&w.home.join(".claude/CLAUDE.md"), "Linked.\n");
    let link = p(&w.home.join(".claude/CLAUDE.md"));
    let read = node
        .call("harness_read", json!({"path": link}))
        .await
        .unwrap();
    assert_eq!(read["text"], "Linked.\n");
    let stale = node
        .call(
            "harness_write",
            json!({"path": link, "text": "x", "etag": "nope"}),
        )
        .await
        .unwrap_err();
    assert_eq!(stale.code, "harness_stale");
    let client = NodeClient::new(Some(&node.url())).unwrap();
    let error = client
        .request(
            Method::POST,
            "/api/call/harness_write",
            Some(json!({"path": link, "text": "x", "etag": "nope"})),
            None,
        )
        .await
        .unwrap_err();
    let error = error.downcast_ref::<NodeError>().unwrap();
    assert_eq!(error.status, StatusCode::CONFLICT);
    assert_eq!(error.code, stale.code);
    node.call(
        "harness_write",
        json!({"path": link, "text": "Changed.\n", "etag": read["etag"]}),
    )
    .await
    .unwrap();
    #[cfg(unix)]
    {
        assert!(
            w.home
                .join(".claude/CLAUDE.md")
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "Changed.\n");
    }

    // Claude Code hooks: add, switch off and on (Ahjo keeps it meanwhile),
    // change and remove.
    let shape = || async {
        node.call(
            "harness_show_shape",
            json!({"dir": p(&w.dir), "harness": "claude"}),
        )
        .await
        .unwrap()
    };
    node.call(
        "harness_create_hook",
        json!({"harness": "claude", "file": settings, "event": "Stop", "command": "say done"}),
    )
    .await
    .unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(saved["hooks"]["Stop"][0]["hooks"][0]["command"], "say done");
    assert_eq!(saved["model"], "opus", "the rest of the file stays");
    let at = json!({"harness": "claude", "file": settings, "event": "Stop", "group": 0, "index": 0, "was": "say done"});
    let mut off = at.clone();
    off["on"] = json!(false);
    node.call("harness_switch_hook", off).await.unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert!(saved["hooks"].get("Stop").is_none());
    let s = shape().await;
    let parked = s["hooks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["run"] == "say done")
        .unwrap()
        .clone();
    assert_eq!(
        (parked["on"].clone(), parked["at"]["parked"].clone()),
        (json!(false), json!(true))
    );
    let mut on = at.clone();
    on["on"] = json!(true);
    on["parked"] = json!(true);
    on["index"] = parked["at"]["index"].clone();
    node.call("harness_switch_hook", on).await.unwrap();
    let mut set = at.clone();
    set["new_command"] = json!("say finished");
    set["new_matcher"] = json!("");
    node.call("harness_edit_hook", set).await.unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(
        saved["hooks"]["Stop"][0]["hooks"][0]["command"],
        "say finished"
    );
    let mut gone = at.clone();
    gone["was"] = json!("say done");
    assert_eq!(
        node.call("harness_delete_hook", gone)
            .await
            .unwrap_err()
            .code,
        "harness_stale",
        "a hook that changed since it was read stays"
    );
    let mut gone = at.clone();
    gone["was"] = json!("say finished");
    node.call("harness_delete_hook", gone).await.unwrap();

    // A setting, set and taken out.
    node.call(
        "harness_edit_setting",
        json!({"harness": "claude", "file": settings, "key": "env.FOO", "value": "bar"}),
    )
    .await
    .unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(saved["env"]["FOO"], "bar");
    // The page encodes JSON text before calling the same command, keeping
    // string values that happen to look like JSON from changing type.
    node.call(
        "harness_edit_setting",
        json!({"harness": "claude", "file": settings, "key": "env.FOO", "value": "\"true\""}),
    )
    .await
    .unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(saved["env"]["FOO"], "true");
    node.call(
        "harness_edit_setting",
        json!({"harness": "claude", "file": settings, "key": "env.FOO", "unset": true}),
    )
    .await
    .unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert!(saved.get("env").is_none());

    // Codex: a switch is Codex's own, and removing a hook moves the
    // switch of the hook after it with it.
    let hooks_json = p(&w.home.join(".codex/hooks.json"));
    let config_toml = w.home.join(".codex/config.toml");
    node.call(
        "harness_switch_hook",
        json!({"harness": "codex", "file": hooks_json, "event": "SessionStart", "group": 0, "index": 1, "was": "second", "on": false}),
    )
    .await
    .unwrap();
    let text = std::fs::read_to_string(&config_toml).unwrap();
    assert!(text.starts_with("# kept\n"), "{text}");
    assert!(
        text.contains(&format!("\"{hooks_json}:session_start:0:1\"")),
        "{text}"
    );
    node.call(
        "harness_delete_hook",
        json!({"harness": "codex", "file": hooks_json, "event": "SessionStart", "group": 0, "index": 0, "was": "first"}),
    )
    .await
    .unwrap();
    let text = std::fs::read_to_string(&config_toml).unwrap();
    assert!(
        text.contains(&format!("\"{hooks_json}:session_start:0:0\"")),
        "{text}"
    );
    assert!(!text.contains(":session_start:0:1"), "{text}");
    let codex = node
        .call(
            "harness_show_shape",
            json!({"dir": p(&w.dir), "harness": "codex"}),
        )
        .await
        .unwrap();
    assert_eq!(codex["hooks"][0]["run"], "second");
    assert_eq!(codex["hooks"][0]["on"], false);
    node.call(
        "harness_edit_setting",
        json!({"harness": "codex", "file": p(&config_toml), "key": "model_reasoning_effort", "value": "high"}),
    )
    .await
    .unwrap();
    let text = std::fs::read_to_string(&config_toml).unwrap();
    assert!(
        text.contains("model_reasoning_effort = \"high\"") && text.starts_with("# kept\n"),
        "{text}"
    );

    node.stop().await;
    for d in [&w.home, &w.srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

async fn started(w: &World) -> Node {
    let config = format!("[harness]\nhome = {:?}\npath = []\n", w.home);
    Node::start(&[sessions::LISTING, ahjo_harness::LISTING], &config)
        .await
        .unwrap()
}

async fn ended(node: Node, w: &World) {
    node.stop().await;
    for d in [&w.home, &w.srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// Every harness is asked for by each of its names: one that is read
/// answers with its id, one that is not says so.
#[tokio::test(flavor = "multi_thread")]
async fn a_harness_answers_to_each_of_its_names() {
    let w = world();
    let node = started(&w).await;
    let shape = |named: &'static str| {
        node.call(
            "harness_show_shape",
            json!({"dir": w.dir, "harness": named}),
        )
    };
    for h in HARNESSES {
        for named in [h.id, h.session, h.name] {
            let answer = shape(named).await;
            if h.reads {
                assert_eq!(answer.unwrap()["harness"], h.id, "{named}");
                continue;
            }
            let refused = answer.unwrap_err();
            assert_eq!(refused.code, "harness_invalid", "{named}");
            let words = format!("Ahjo does not read what {} gets yet; it reads", h.name);
            assert!(refused.message.starts_with(&words), "{refused:?}");
        }
    }
    let unknown = shape("gemini").await.unwrap_err();
    assert_eq!(unknown.code, "harness_invalid");
    for h in HARNESSES {
        assert_eq!(unknown.message.contains(h.id), h.reads, "{unknown:?}");
    }
    ended(node, &w).await;
}

/// A harness Ahjo only shows is not edited, whichever command asks, and the
/// file named stays as it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_harness_that_is_only_shown_is_not_edited() {
    let w = world();
    let node = started(&w).await;
    // Another harness's file, which one that is only shown can read too.
    let file = w.home.join(".claude/settings.json");
    let before = std::fs::read_to_string(&file).unwrap();
    for h in HARNESSES.iter().filter(|h| !h.edits) {
        let hook = |more: Value| {
            let mut input = json!({"harness": h.session, "file": file, "event": "PreToolUse",
                                   "group": 0, "index": 0, "was": "guard"});
            let fields = more.as_object().unwrap().clone();
            input.as_object_mut().unwrap().extend(fields);
            input
        };
        for (command, input) in [
            (
                "harness_create_hook",
                json!({"harness": h.id, "file": file, "event": "Stop", "command": "x"}),
            ),
            ("harness_edit_hook", hook(json!({"new_command": "x"}))),
            ("harness_switch_hook", hook(json!({"on": false}))),
            ("harness_delete_hook", hook(json!({}))),
            (
                "harness_edit_setting",
                json!({"harness": h.id, "file": file, "key": "model", "value": "x"}),
            ),
        ] {
            let refused = node.call(command, input).await.unwrap_err();
            assert_eq!(refused.code, "harness_invalid", "{command}: {refused:?}");
            let words = format!("Ahjo shows {}'s hooks and settings", h.name);
            assert!(
                refused.message.starts_with(&words),
                "{command}: {refused:?}"
            );
        }
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
    ended(node, &w).await;
}

/// The user and the agents on this machine are given Claude Code's and Codex's
/// files as they are, what may be a secret too, and change what they were
/// given: a chat alone has it hidden (`bin/ahjo/tests/mcp.rs`).
#[tokio::test(flavor = "multi_thread")]
async fn a_value_that_may_be_a_secret_is_shown_and_outlives_an_edit() {
    let w = world();
    let claude = w.home.join(".claude/settings.json");
    let config = w.home.join(".codex/config.toml");
    let codex_hooks = w.home.join(".codex/hooks.json");
    let hook = |run: &str| json!({"type": "command", "command": run});
    let secret_hooks = json!({"Stop": [{"matcher": "", "hooks": [
        hook("curl -u me:wren one"), hook("curl -u me:wren two"),
        {"type": "prompt", "prompt": "Say done."},
    ]}]});
    put(
        &claude,
        &json!({
            "env": {"PLACE": "wren", "OTHER": "wren too"},
            "permissions": {"allow": ["Bash(API_KEY=wren deploy:*)", "WebFetch"]},
            "hooks": secret_hooks,
        })
        .to_string(),
    );
    put(
        &config,
        "[model_providers.corp]\nbase_url = \"https://a.example\"\n\n\
         [model_providers.corp.http_headers]\nX-Team = \"wren\"\n\n\
         [mcp_servers.mail]\ncommand = \"mail\"\nargs = [\"--token\", \"wren\"]\n",
    );
    put(&codex_hooks, &json!({"hooks": secret_hooks}).to_string());
    let node = started(&w).await;
    let shape = |harness: &'static str| {
        let asked = json!({"dir": w.dir, "harness": harness});
        let answer = node.call("harness_show_shape", asked);
        async move { answer.await.unwrap() }
    };
    let setting = |shape: &Value, key: &str| {
        let all = shape["settings"].as_array().unwrap();
        let found = all.iter().find(|s| s["key"] == key);
        found.unwrap_or_else(|| panic!("{key} in {shape:#}"))["value"].clone()
    };
    let saved = |file: &Path| std::fs::read_to_string(file).unwrap();
    let json_in = |file: &Path| serde_json::from_str::<Value>(&saved(file)).unwrap();

    let seen = shape("claude").await;
    assert_eq!(setting(&seen, "env.PLACE"), "wren");
    let mut allow = setting(&seen, "permissions.allow");
    allow.as_array_mut().unwrap().push(json!("Read"));
    let set = |harness: &str, file: &Path, key: &str, value: &Value| {
        node.call(
            "harness_edit_setting",
            json!({"harness": harness, "file": file, "key": key, "value": value.to_string()}),
        )
    };
    set("claude", &claude, "permissions.allow", &allow)
        .await
        .unwrap();
    assert_eq!(
        json_in(&claude)["permissions"]["allow"],
        json!(["Bash(API_KEY=wren deploy:*)", "WebFetch", "Read"])
    );
    let mut corp = setting(&shape("codex").await, "model_providers.corp");
    corp["base_url"] = json!("https://b.example");
    set("codex", &config, "model_providers.corp", &corp)
        .await
        .unwrap();
    let text = saved(&config);
    assert!(text.contains("base_url = \"https://b.example\""), "{text}");
    let at = text.find("X-Team").expect("the header");
    assert!(text[at..].starts_with("X-Team = \"wren\""), "{text}");

    set("claude", &claude, "env.PLACE", &json!("here"))
        .await
        .unwrap();
    assert_eq!(json_in(&claude)["env"]["PLACE"], "here");

    for (harness, file) in [("claude", &claude), ("codex", &codex_hooks)] {
        let seen = shape(harness).await;
        let run = |index: usize| {
            let all = seen["hooks"].as_array().unwrap();
            let at = |h: &&Value| h["at"]["event"] == "Stop" && h["at"]["index"] == index;
            all.iter().find(at).unwrap()["run"].clone()
        };
        let at = |index: usize, was: Value, more: Value| {
            let mut input = json!({"harness": harness, "file": file, "event": "Stop",
                                   "group": 0, "index": index, "was": was});
            let more = more.as_object().unwrap().clone();
            input.as_object_mut().unwrap().extend(more);
            input
        };
        let hooks = || json_in(file)["hooks"]["Stop"][0]["hooks"].clone();
        // A prompt does not become a command.
        let edit = at(2, run(2), json!({"new_command": "Say done now."}));
        let refused = node.call("harness_edit_hook", edit).await.unwrap_err();
        assert_eq!(refused.code, "harness_invalid", "{refused:?}");
        assert_eq!(run(0), "curl -u me:wren one");
        // The timeout alone, the command left out or given back.
        let edit = at(0, run(0), json!({"new_timeout": 5}));
        node.call("harness_edit_hook", edit).await.unwrap();
        let edit = at(1, run(1), json!({"new_timeout": 6, "new_command": run(1)}));
        node.call("harness_edit_hook", edit).await.unwrap();
        // A hook that is a prompt stays one.
        let edit = at(2, run(2), json!({"new_timeout": 7}));
        node.call("harness_edit_hook", edit).await.unwrap();
        assert_eq!(
            hooks(),
            json!([
                {"type": "command", "command": "curl -u me:wren one", "timeout": 5},
                {"type": "command", "command": "curl -u me:wren two", "timeout": 6},
                {"type": "prompt", "prompt": "Say done.", "timeout": 7},
            ]),
            "{harness}"
        );
        // Switched by what it shows, off and on.
        let off = at(0, run(0), json!({"on": false}));
        node.call("harness_switch_hook", off).await.unwrap();
        let seen = shape(harness).await;
        let all = seen["hooks"].as_array().unwrap();
        let off = all.iter().find(|h| h["on"] == false).unwrap();
        let mut on = at(0, off["run"].clone(), json!({"on": true}));
        for part in ["group", "index", "parked"] {
            on[part] = off["at"][part].clone();
        }
        node.call("harness_switch_hook", on).await.unwrap();
        let seen = shape(harness).await;
        let all = seen["hooks"].as_array().unwrap();
        assert!(all.iter().all(|h| h["on"] == true), "{seen:#}");
        assert!(saved(file).contains("me:wren one"), "{harness}");
        // The first is removed; a stale page's second try takes no other.
        let last = hooks().as_array().unwrap().len() - 1;
        let first = (0..=last)
            .find(|n| hooks()[*n]["timeout"] == 5)
            .expect("the first hook");
        let gone = at(first, run(0), json!({}));
        node.call("harness_delete_hook", gone.clone())
            .await
            .unwrap();
        for index in 0..last {
            let mut again = gone.clone();
            again["index"] = json!(index);
            let refused = node.call("harness_delete_hook", again).await.unwrap_err();
            assert_eq!(refused.code, "harness_stale", "{refused:?}");
        }
        assert_eq!(hooks().as_array().unwrap().len(), last, "{harness}");
    }
    ended(node, &w).await;
}

/// An edit keeps the matcher it gives back, and moves Codex's switch and trust
/// along with the hook.
#[tokio::test(flavor = "multi_thread")]
async fn a_matcher_and_codex_trust_outlive_an_edit() {
    let w = world();
    let file = w.home.join(".codex/hooks.json");
    let config = w.home.join(".codex/config.toml");
    let hook = |run: &str| json!({"type": "command", "command": run});
    let group = json!({"matcher": "TOKEN=wren",
                       "hooks": [hook("curl -u me:wren one"), hook("two")]});
    put(&file, &json!({"hooks": {"Stop": [group]}}).to_string());
    let key =
        |group: usize, index: usize| format!("{}:stop:{group}:{index}", file.to_string_lossy());
    let state = format!(
        "[hooks.state.{:?}]\nenabled = false\ntrusted_hash = \"kept\"\n",
        key(0, 0)
    );
    put(&config, &state);
    let node = started(&w).await;
    let asked = json!({"dir": w.dir, "harness": "codex"});
    let seen = node.call("harness_show_shape", asked).await.unwrap();
    let matcher = &seen["hooks"][0]["matcher"];
    let mut edit = json!({"harness": "codex", "file": file, "event": "Stop", "group": 0,
                          "index": 0, "was": "curl -u me:wren one", "new_matcher": matcher,
                          "new_timeout": 5});
    node.call("harness_edit_hook", edit.clone()).await.unwrap();
    let mut changed = hook("curl -u me:wren one");
    changed["timeout"] = json!(5);
    assert_eq!(
        settings_in(&file)["hooks"]["Stop"],
        json!([{"matcher": "TOKEN=wren", "hooks": [changed, hook("two")]}])
    );
    let states = || settings_in(&config)["hooks"]["state"].clone();
    let state = json!({"enabled": false, "trusted_hash": "kept"});
    assert_eq!(states(), json!({key(0, 0): state}));
    // Another matcher moves the hook, and its entry with it.
    edit["new_matcher"] = json!("Bash");
    node.call("harness_edit_hook", edit).await.unwrap();
    assert_eq!(
        settings_in(&file)["hooks"]["Stop"],
        json!([{"matcher": "TOKEN=wren", "hooks": [hook("two")]},
               {"matcher": "Bash", "hooks": [changed]}])
    );
    assert_eq!(states(), json!({key(1, 0): state}));
    ended(node, &w).await;
}

/// Of hooks that run one command, a change reaches the one it names by its
/// matcher, or none. An older app names no matcher, and is taken at its place
/// as before (ahjo-8n1wd).
#[tokio::test(flavor = "multi_thread")]
async fn a_change_never_reaches_another_hook_that_runs_the_same() {
    let w = world();
    let claude = w.home.join(".claude/settings.json");
    let codex = w.home.join(".codex/hooks.json");
    let node = started(&w).await;
    let group = |matcher: &str| json!({"matcher": matcher, "hooks": [{"type": "command", "command": "echo same"}]});
    let bare = json!({"hooks": [{"type": "command", "command": "echo same"}]});
    let changes = [
        ("harness_switch_hook", json!({"on": false})),
        ("harness_edit_hook", json!({"new_command": "echo other"})),
        ("harness_delete_hook", json!({})),
    ];
    for (harness, file) in [("claude", &claude), ("codex", &codex)] {
        let named = |place: usize, more: &Value, matcher: Option<&str>| {
            let mut input = json!({"harness": harness, "file": file, "event": "PreToolUse",
                                   "group": place, "index": 0, "was": "echo same"});
            let fields = input.as_object_mut().unwrap();
            fields.extend(more.as_object().unwrap().clone());
            fields.extend(matcher.map(|m| ("matcher".to_owned(), json!(m))));
            input
        };
        for (command, more) in &changes {
            // Bash's hook went on disk, so the others moved up.
            let moved = json!({"hooks": {"PreToolUse": [group("Edit"), bare]}});
            put(file, &moved.to_string());
            for (place, was) in [(0, "Bash"), (0, ""), (1, "Edit")] {
                let input = named(place, more, Some(was));
                let refused = node.call(command, input).await.unwrap_err();
                assert_eq!(refused.code, "harness_stale", "{harness} {command}");
                assert_eq!(settings_in(file), moved);
            }
            for (place, was) in [(0, Some("Edit")), (1, Some("")), (1, Some("*")), (0, None)] {
                put(file, &moved.to_string());
                let input = named(place, more, was);
                node.call(command, input).await.unwrap();
            }
        }
    }
    // Nor is one that was switched off.
    put(
        &claude,
        &json!({"hooks": {"PreToolUse": [group("Bash"), group("Edit")]}}).to_string(),
    );
    let call = |place: usize, parked: bool, on: bool, matcher: &str| {
        let input = json!({"harness": "claude", "file": claude, "event": "PreToolUse",
                           "group": 0, "index": place, "was": "echo same", "parked": parked,
                           "on": on, "matcher": matcher});
        node.call("harness_switch_hook", input)
    };
    let asked = json!({"dir": w.dir, "harness": "claude"});
    let seen = node.call("harness_show_shape", asked).await.unwrap();
    assert_eq!(seen["takes_matcher"], true);
    let all = seen["hooks"].as_array().unwrap();
    let kept = all.iter().filter(|h| h["at"]["parked"] == true).count();
    call(0, false, false, "Bash").await.unwrap();
    call(0, false, false, "Edit").await.unwrap();
    let refused = call(kept, true, true, "Edit").await.unwrap_err();
    assert_eq!(refused.code, "harness_stale");
    call(kept, true, true, "Bash").await.unwrap();
    assert_eq!(
        settings_in(&claude)["hooks"]["PreToolUse"],
        json!([group("Bash")])
    );
    ended(node, &w).await;
}

/// What rests on a settings file names it in full, so that a chat which may
/// not see the file is not told either.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_out_by_a_settings_file_names_it_in_full() {
    let w = world();
    let local = w.dir.join(".claude/settings.local.json");
    let refused = json!({ "disabledMcpjsonServers": ["weather"] });
    put(&local, &refused.to_string());
    let servers = json!({ "mcpServers": { "beds": { "command": "own" } } });
    put(&w.home.join(".claude.json"), &servers.to_string());
    let codex = w.home.join(".codex/config.toml");
    let trust = format!(
        "[projects.{:?}]\ntrust_level = \"untrusted\"\n",
        w.project.to_string_lossy()
    );
    put(&codex, &trust);
    put(
        &w.project.join(".codex/config.toml"),
        "[mcp_servers.beds]\ncommand = \"beds-mcp\"\n",
    );
    let hooks =
        json!({ "hooks": { "Stop": [{ "hooks": [{ "type": "command", "command": "x" }] }] } });
    put(&w.project.join(".codex/hooks.json"), &hooks.to_string());
    let node = started(&w).await;
    let shape = async |harness: &str| {
        let asked = json!({ "dir": w.dir.to_string_lossy(), "harness": harness });
        node.call("harness_show_shape", asked).await.unwrap()
    };
    let says = |list: &Value, key: &str, file: &Path| {
        let file = file.to_string_lossy();
        let all = list.as_array().unwrap().iter();
        let words = all.filter_map(|one| one[key].as_str());
        words.filter(|why| why.contains(&*file)).count()
    };
    let claude = shape("claude").await;
    assert_eq!(says(&claude["servers"], "why", &local), 1, "{claude:#}");
    let project = w.project.join(".mcp.json");
    assert_eq!(says(&claude["servers"], "why", &project), 1, "{claude:#}");
    let shown = shape("codex").await;
    assert_eq!(says(&shown["servers"], "why", &codex), 1, "{shown:#}");
    assert_eq!(says(&shown["instructions"], "why", &codex), 1, "{shown:#}");
    // The user's two hooks and the project's one.
    assert_eq!(says(&shown["hooks"], "note", &codex), 3, "{shown:#}");
    ended(node, &w).await;
}

/// A hook switched off is kept with its file's full path, however the file
/// was named: whether a chat may see it goes by that path.
#[tokio::test(flavor = "multi_thread")]
async fn a_hook_switched_off_names_its_file_in_full() {
    let w = world();
    let node = started(&w).await;
    let mut switch = json!({"harness": "claude", "file": "~/.claude/settings.json",
                            "event": "PreToolUse", "group": 0, "index": 0, "was": "guard",
                            "on": false});
    let call = |input: Value| node.call("harness_switch_hook", input);
    call(switch.clone()).await.unwrap();
    let asked = json!({"dir": w.dir, "harness": "claude"});
    let seen = node.call("harness_show_shape", asked).await.unwrap();
    let hooks = seen["hooks"].as_array().unwrap();
    let off = hooks.iter().find(|h| h["at"]["parked"] == true).unwrap();
    assert_eq!(off["file"], json!(w.home.join(".claude/settings.json")));
    (switch["on"], switch["parked"]) = (json!(true), json!(true));
    switch["index"] = off["at"]["index"].clone();
    call(switch).await.unwrap();
    let text = std::fs::read_to_string(w.home.join(".claude/settings.json")).unwrap();
    assert!(text.contains("guard"), "{text}");
    ended(node, &w).await;
}

/// A file that does not read is named with the line at fault, and nothing
/// of the line is quoted: it may hold a secret.
#[tokio::test(flavor = "multi_thread")]
async fn a_broken_file_is_named_and_not_quoted() {
    let w = world();
    put(
        &w.home.join(".codex/config.toml"),
        "model = \"gpt\"\n\napi_key = \"wren\" wren\n",
    );
    put(&w.home.join(".claude/settings.json"), "{\"apiKey\": wren}");
    let node = started(&w).await;
    for (harness, said) in [
        ("codex", "config.toml does not read as TOML: line 3"),
        ("claude", "settings.json does not read as JSON"),
    ] {
        let shape = node
            .call(
                "harness_show_shape",
                json!({"dir": w.dir, "harness": harness}),
            )
            .await
            .unwrap();
        assert!(shape["notes"].to_string().contains(said), "{shape:#}");
        assert!(!shape.to_string().contains("wren"), "{shape:#}");
        // Nor does the refusal of an edit.
        let file = w.home.join(match harness {
            "codex" => ".codex/config.toml",
            _ => ".claude/settings.json",
        });
        let edit = json!({"harness": harness, "file": file, "key": "model", "value": "x"});
        let refused = node.call("harness_edit_setting", edit).await.unwrap_err();
        assert!(refused.message.contains(said), "{refused:?}");
        assert!(!refused.message.contains("wren"), "{refused:?}");
    }
    ended(node, &w).await;
}

/// Given back as it was answered, a command or a prompt stays as the file has
/// it, down to its last newline. Hooks in a form no harness reads are
/// refused, and the file stays.
#[tokio::test(flavor = "multi_thread")]
async fn an_untouched_command_stays_whole_and_odd_hooks_are_refused() {
    let w = world();
    let claude = w.home.join(".claude/settings.json");
    let codex = w.home.join(".codex/hooks.json");
    let node = started(&w).await;
    let edit = |harness: &str, file: &Path, was: &str| {
        let edit = json!({"harness": harness, "file": file, "event": "Stop", "group": 0,
                          "index": 0, "was": was, "new_command": was, "new_timeout": 5});
        node.call("harness_edit_hook", edit)
    };
    for hook in [
        json!({"type": "command", "command": "cat <<'E'\nhi\nE\n"}),
        json!({"type": "prompt", "prompt": "Say if it is done.\n"}),
    ] {
        put(
            &claude,
            &json!({"hooks": {"Stop": [{"hooks": [hook]}]}}).to_string(),
        );
        let asked = json!({"dir": w.dir, "harness": "claude"});
        let seen = node.call("harness_show_shape", asked).await.unwrap();
        let run = seen["hooks"][0]["run"].as_str().unwrap().to_owned();
        edit("claude", &claude, &run).await.unwrap();
        let text = std::fs::read_to_string(&claude).unwrap();
        let saved: Value = serde_json::from_str(&text).unwrap();
        let mut now = hook.clone();
        now["timeout"] = json!(5);
        assert_eq!(saved["hooks"]["Stop"][0]["hooks"][0], now);
    }
    // Nor is a state of Codex's own that is no table.
    put(
        &codex,
        r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"x"}]}]}}"#,
    );
    let config = w.home.join(".codex/config.toml");
    let state = format!("[hooks.state]\n\"{}:stop:0:0\" = true\n", codex.display());
    put(&config, &state);
    let off = json!({"harness": "codex", "file": codex, "event": "Stop", "group": 0,
                     "index": 0, "was": "x", "on": false});
    let refused = node.call("harness_switch_hook", off).await.unwrap_err();
    assert_eq!(refused.code, "harness_invalid", "{refused:?}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), state);
    std::fs::remove_file(&config).unwrap();
    // What else the file has under `hooks` is not in the way.
    put(&claude, r#"{"hooks":{"_note":"mine"}}"#);
    let new = json!({"harness": "claude", "file": claude, "event": "Stop", "command": "x"});
    node.call("harness_create_hook", new).await.unwrap();
    let text = std::fs::read_to_string(&claude).unwrap();
    assert!(text.contains("_note") && text.contains("Stop"), "{text}");
    for odd in [
        "[]",
        r#"{"hooks":[]}"#,
        r#"{"hooks":{"Stop":{}}}"#,
        r#"{"hooks":{"Stop":["x"]}}"#,
        r#"{"hooks":{"Stop":[{"hooks":["x"]}]}}"#,
    ] {
        for (harness, file) in [("claude", &claude), ("codex", &codex)] {
            put(file, odd);
            let refused = edit(harness, file, "x").await.unwrap_err();
            assert_eq!(
                refused.code, "harness_invalid",
                "{harness} {odd}: {refused:?}"
            );
            let new = json!({"harness": harness, "file": file, "event": "Stop", "command": "x"});
            let refused = node.call("harness_create_hook", new).await.unwrap_err();
            assert_eq!(
                refused.code, "harness_invalid",
                "{harness} {odd}: {refused:?}"
            );
            assert_eq!(std::fs::read_to_string(file).unwrap(), odd);
        }
    }
    ended(node, &w).await;
}

/// The value of a settings file, JSON or TOML.
fn settings_in(file: &Path) -> Value {
    let text = std::fs::read_to_string(file).unwrap();
    match file.extension().unwrap().to_str() {
        Some("toml") => serde_json::to_value(toml::from_str::<toml::Value>(&text).unwrap()),
        _ => serde_json::from_str(&text),
    }
    .unwrap()
}

/// `v` without the objects that are empty, or are once those in them went.
fn without_empty(mut v: Value) -> Value {
    if let Some(map) = v.as_object_mut() {
        for inner in map.values_mut() {
            *inner = without_empty(inner.take());
        }
        map.retain(|_, v| v.as_object().is_none_or(|o| !o.is_empty()));
    }
    v
}

/// Every setting is changed and taken out by the key it is shown with, and
/// nothing else in the file is: also one whose name has a dot in it.
#[tokio::test(flavor = "multi_thread")]
async fn a_setting_is_changed_by_the_key_it_is_shown_with() {
    let w = world();
    let dir = w.srv.join("my.proj");
    put(&dir.join(".git/HEAD"), "ref: refs/heads/main\n");
    let project = dir.to_string_lossy().into_owned();
    let claude = w.home.join(".claude/settings.json");
    let codex = w.home.join(".codex/config.toml");
    put(
        &claude,
        &json!({
            "model": "opus",
            "top.level": "old",
            "env": {"FOO": "bar"},
            "modelOverrides": {"claude-opus-4": "other", "claude-opus-4.1": "old"},
            "enabledPlugins": {"fmt@acme.io": true, "fmt@acme": false},
        })
        .to_string(),
    );
    put(
        &codex,
        &format!(
            "# kept\nmodel = \"gpt\"\nsince = 2026-01-02\n\n\
             [profiles.\"gpt-5.6\"]\nmodel = \"x\"\n\n[profiles.gpt-5]\nmodel = \"y\"\n\n\
             [plugins.\"fmt@acme.io\"]\nenabled = true\n\n\
             [projects.{project:?}]\ntrust_level = \"trusted\"\n"
        ),
    );
    let trust = format!("projects.{project}.trust_level");
    let node = started(&w).await;
    for (harness, file, shown) in [
        (
            "claude",
            &claude,
            vec![
                ("model", vec!["model"]),
                ("top.level", vec!["top.level"]),
                ("env.FOO", vec!["env", "FOO"]),
                (
                    "modelOverrides.claude-opus-4",
                    vec!["modelOverrides", "claude-opus-4"],
                ),
                (
                    "modelOverrides.claude-opus-4.1",
                    vec!["modelOverrides", "claude-opus-4.1"],
                ),
                (
                    "enabledPlugins.fmt@acme.io",
                    vec!["enabledPlugins", "fmt@acme.io"],
                ),
                (
                    "enabledPlugins.fmt@acme",
                    vec!["enabledPlugins", "fmt@acme"],
                ),
            ],
        ),
        (
            "codex",
            &codex,
            vec![
                ("model", vec!["model"]),
                ("since", vec!["since"]),
                ("profiles.gpt-5.6", vec!["profiles", "gpt-5.6"]),
                ("profiles.gpt-5", vec!["profiles", "gpt-5"]),
                ("plugins.fmt@acme.io", vec!["plugins", "fmt@acme.io"]),
                (&trust, vec!["projects", &project, "trust_level"]),
            ],
        ),
    ] {
        let asked = json!({"dir": dir, "harness": harness});
        let shape = node.call("harness_show_shape", asked).await.unwrap();
        let settings = shape["settings"].as_array().unwrap().iter();
        let mut keys: Vec<&str> = settings
            .filter(|s| s["file"] == json!(file))
            .map(|s| s["key"].as_str().unwrap())
            .collect();
        let mut expected: Vec<&str> = shown.iter().map(|(key, _)| *key).collect();
        keys.sort();
        expected.sort();
        assert_eq!(keys, expected, "{harness}");

        let text = std::fs::read_to_string(file).unwrap();
        for (key, names) in shown {
            let edit = |more: Value| {
                let mut edit = json!({"harness": harness, "file": file, "key": key});
                let more = more.as_object().unwrap().clone();
                edit.as_object_mut().unwrap().extend(more);
                node.call("harness_edit_setting", edit)
            };
            let (last, above) = names.split_last().unwrap();
            let place = |v: &mut Value, new: Option<Value>| {
                let map = above.iter().fold(v, |v, name| &mut v[*name]);
                match new {
                    Some(new) => map[*last] = new,
                    None => drop(map.as_object_mut().unwrap().shift_remove(*last)),
                }
            };
            let mut want = settings_in(file);
            place(&mut want, Some(json!("changed")));
            edit(json!({"value": "changed"})).await.unwrap();
            assert_eq!(settings_in(file), want, "{harness}: {key} set");
            place(&mut want, None);
            edit(json!({"unset": true})).await.unwrap();
            assert_eq!(
                without_empty(settings_in(file)),
                without_empty(want),
                "{harness}: {key} taken out"
            );
            put(file, &text);
        }
    }
    ended(node, &w).await;
}

/// What is new goes below a name with a dot in it, and the rest of what it is
/// in outlives an edit. A key that could mean two settings, or that would put
/// one in another's place, is refused and the file stays.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_setting_goes_below_a_dotted_name_or_is_refused() {
    let w = world();
    let claude = w.home.join(".claude/settings.json");
    let codex = w.home.join(".codex/config.toml");
    let options = json!({"options": {"apiKey": "wren"}});
    put(
        &claude,
        &json!({"pluginConfigs": {"fmt@acme.io": options}}).to_string(),
    );
    put(
        &codex,
        "[profiles.\"gpt-5.6\"]\nmodel = \"x\"\nmade = 1979-05-27T07:32:00Z\n",
    );
    let node = started(&w).await;
    let set = |harness: &str, file: &Path, key: &str, value: Value| {
        node.call(
            "harness_edit_setting",
            json!({"harness": harness, "file": file, "key": key, "value": value.to_string()}),
        )
    };
    let shown = async |harness: &str, key: &str| {
        let asked = json!({"dir": w.dir, "harness": harness});
        let shape = node.call("harness_show_shape", asked).await.unwrap();
        let all = shape["settings"].as_array().unwrap();
        let found = all.iter().find(|s| s["key"] == key);
        found.unwrap_or_else(|| panic!("{key} in {shape:#}"))["value"].clone()
    };

    let plugin = "pluginConfigs.fmt@acme.io";
    set(
        "claude",
        &claude,
        &format!("{plugin}.options.width"),
        json!(80),
    )
    .await
    .unwrap();
    // Given back by its own key and as part of what it is in.
    let mut config = shown("claude", plugin).await;
    config["options"]["width"] = json!(90);
    set("claude", &claude, plugin, config.clone())
        .await
        .unwrap();
    config["options"]["tabs"] = json!(true);
    set(
        "claude",
        &claude,
        "pluginConfigs",
        json!({"fmt@acme.io": config}),
    )
    .await
    .unwrap();
    assert_eq!(
        settings_in(&claude),
        json!({"pluginConfigs": {"fmt@acme.io": {"options":
               {"apiKey": "wren", "width": 90, "tabs": true}}}})
    );

    set("codex", &codex, "profiles.gpt-5.6.effort", json!("high"))
        .await
        .unwrap();
    // A date comes back as the date it was, not as a text or a table.
    let mut profile = shown("codex", "profiles.gpt-5.6").await;
    profile["model"] = json!("z");
    set("codex", &codex, "profiles.gpt-5.6", profile)
        .await
        .unwrap();
    let text = std::fs::read_to_string(&codex).unwrap();
    let want =
        "[profiles.\"gpt-5.6\"]\nmodel = \"z\"\nmade = 1979-05-27T07:32:00Z\neffort = \"high\"\n";
    let read = |text: &str| toml::from_str::<toml::Value>(text).unwrap();
    assert_eq!(read(&text), read(want), "{text}");

    put(
        &claude,
        r#"{"a": {"b.c": 1, "b": {"c": 2}}, "m": {"opus-4": "x"}}"#,
    );
    put(
        &codex,
        "[a]\n\"b.c\" = 1\n\n[a.b]\nc = 2\n\n[m]\nopus-4 = \"x\"\n",
    );
    for (harness, file) in [("claude", &claude), ("codex", &codex)] {
        let before = std::fs::read_to_string(file).unwrap();
        for (key, said) in [
            ("a.b.c", "\"a\".\"b.c\""),
            ("m.opus-4.1", "m.opus-4 is a value"),
            // The way out it names works, see the next test.
            ("m.opus-4.1", "m.\"opus-4.1\""),
            ("m..x", "empty name"),
            ("m.\"opus-4.1", "in quotes that does not end"),
            ("m.\"opus\"-4.1", "in quotes that does not end"),
        ] {
            let refused = set(harness, file, key, json!("new")).await.unwrap_err();
            assert_eq!(refused.code, "harness_invalid", "{key}: {refused:?}");
            assert!(refused.message.contains(said), "{key}: {refused:?}");
        }
        let unset = json!({"harness": harness, "file": file, "key": "a.b.c", "unset": true});
        let refused = node.call("harness_edit_setting", unset).await.unwrap_err();
        assert_eq!(refused.code, "harness_invalid", "{refused:?}");
        assert_eq!(std::fs::read_to_string(file).unwrap(), before, "{harness}");
    }
    ended(node, &w).await;
}

/// A name in quotes is taken whole: the one that is there is changed or taken
/// out, and a new one keeps its dots. Taking out what is not there is refused,
/// and makes no file.
#[tokio::test(flavor = "multi_thread")]
async fn a_name_in_quotes_is_taken_whole() {
    let w = world();
    let claude = w.home.join(".claude/settings.json");
    let codex = w.home.join(".codex/config.toml");
    let all = json!({
        "a": {"b.c": 1, "b": {"c": 2}},
        "enabledPlugins": {"fmt@acme.io": true},
        "modelOverrides": {"claude-opus-4": "other", "claude-opus-4.1": "old"},
        "profiles": {"gpt-5.6": {"effort": "low", "model": "x"}},
    });
    let node = started(&w).await;
    for (harness, file) in [("claude", &claude), ("codex", &codex)] {
        let edit = |key: &str, more: Value| {
            let mut edit = json!({"harness": harness, "file": file, "key": key});
            let more = more.as_object().unwrap().clone();
            edit.as_object_mut().unwrap().extend(more);
            node.call("harness_edit_setting", edit)
        };
        let text = match harness {
            "claude" => all.to_string(),
            _ => "[a]\n\"b.c\" = 1\nb.c = 2\n[enabledPlugins]\n\"fmt@acme.io\" = true\n\
                  [modelOverrides]\nclaude-opus-4 = \"other\"\n\"claude-opus-4.1\" = \"old\"\n\
                  [profiles.\"gpt-5.6\"]\neffort = \"low\"\nmodel = \"x\"\n"
                .to_owned(),
        };
        for (key, names) in [
            (r#"a."b.c""#, vec!["a", "b.c"]),
            (r#"a."b".c"#, vec!["a", "b", "c"]),
            (
                r#"modelOverrides."claude-opus-4.1""#,
                vec!["modelOverrides", "claude-opus-4.1"],
            ),
            (
                r#""enabledPlugins"."fmt@acme.io""#,
                vec!["enabledPlugins", "fmt@acme.io"],
            ),
            (
                r#"profiles."gpt-5.6".model"#,
                vec!["profiles", "gpt-5.6", "model"],
            ),
            // New ones.
            (r#"m."opus-4.1""#, vec!["m", "opus-4.1"]),
            (
                r#"modelOverrides."claude-opus-4.2""#,
                vec!["modelOverrides", "claude-opus-4.2"],
            ),
            (
                r#"profiles."say \"5.7\"".model"#,
                vec!["profiles", "say \"5.7\"", "model"],
            ),
        ] {
            put(file, &text);
            let mut want = all.clone();
            let place = names.iter().fold(&mut want, |v, name| &mut v[*name]);
            *place = json!("changed");
            edit(key, json!({"value": "changed"})).await.unwrap();
            assert_eq!(settings_in(file), want, "{harness}: {key} set");
            edit(key, json!({"unset": true})).await.unwrap();
            let (last, above) = names.split_last().unwrap();
            let map = above.iter().fold(&mut want, |v, name| &mut v[*name]);
            map.as_object_mut().unwrap().remove(*last);
            assert_eq!(
                without_empty(settings_in(file)),
                without_empty(want),
                "{harness}: {key} taken out"
            );
            let before = std::fs::read_to_string(file).unwrap();
            let refused = edit(key, json!({"unset": true})).await.unwrap_err();
            assert_eq!(refused.code, "harness_not_found", "{key}: {refused:?}");
            assert!(refused.message.contains(key), "{key}: {refused:?}");
            assert_eq!(std::fs::read_to_string(file).unwrap(), before);
        }
        std::fs::remove_file(file).unwrap();
        let refused = edit("model", json!({"unset": true})).await.unwrap_err();
        assert_eq!(refused.code, "harness_not_found", "{refused:?}");
        assert!(!file.exists(), "{harness}");
    }
    ended(node, &w).await;
}

/// A change to a Codex setting changes that value in the file's text and
/// nothing else: the comments above, beside and at the top stay.
#[tokio::test(flavor = "multi_thread")]
async fn a_codex_setting_changes_with_its_comments_kept() {
    let w = world();
    let codex = w.home.join(".codex/config.toml");
    let text = "\
# My notes on this file.

# The one I like.
model = \"gpt\" # why
notify = [
  \"say\", # aloud
]
tui.theme = 'light' # dotted

# Two of them.
[profiles.\"gpt-5.6\"] # new
# How it thinks.
effort = \"low\" # slow
limit = 0x10
";
    let node = started(&w).await;
    let edit = |key: &str, value: Value| {
        let mut edit = json!({"harness": "codex", "file": codex, "key": key});
        match value {
            Value::Null => edit["unset"] = json!(true),
            value => edit["value"] = json!(value.to_string()),
        }
        node.call("harness_edit_setting", edit)
    };
    let profile = "profiles.gpt-5.6";
    for (key, value, from, to) in [
        ("model", json!("new"), "\"gpt\"", "\"new\""),
        ("tui.theme", json!("dark"), "'light'", "\"dark\""),
        ("profiles.gpt-5.6.effort", json!(1), "\"low\"", "1"),
        // As the page sends a table: whole.
        (
            profile,
            json!({"effort": "high", "limit": 16}),
            "\"low\"",
            "\"high\"",
        ),
        (profile, json!({"effort": "low"}), "limit = 0x10\n", ""),
        (
            "tui",
            json!({"theme": "light", "tabs": 2}),
            "# dotted\n",
            "# dotted\ntui.tabs = 2\n",
        ),
        ("fresh", json!(1), "# dotted\n", "# dotted\nfresh = 1\n"),
        ("model", Value::Null, "model = \"gpt\" # why\n", ""),
        (
            "tui.theme",
            Value::Null,
            "tui.theme = 'light' # dotted\n",
            "",
        ),
    ] {
        assert_eq!(text.matches(from).count(), 1, "{from}");
        put(&codex, text);
        edit(key, value.clone()).await.unwrap();
        let now = std::fs::read_to_string(&codex).unwrap();
        assert_eq!(now, text.replace(from, to), "{key} = {value}");
    }
    // What the file starts with stays at its start, whatever comes or goes.
    for (key, value, before, after) in [
        (
            "model",
            json!("x"),
            "# Mine.\n\n[a]\nb = 1\n",
            "# Mine.\n\nmodel = \"x\"\n[a]\nb = 1\n",
        ),
        (
            "model",
            json!("x"),
            "# On a.\n[a]\nb = 1\n",
            "model = \"x\"\n# On a.\n[a]\nb = 1\n",
        ),
        ("model", json!("x"), "# Mine.", "# Mine.\nmodel = \"x\"\n"),
        ("a", Value::Null, "# Mine.\n[a]\nb = 1\n", "# Mine.\n"),
    ] {
        put(&codex, before);
        edit(key, value).await.unwrap();
        assert_eq!(std::fs::read_to_string(&codex).unwrap(), after);
    }
    ended(node, &w).await;
}

/// A file that is there and cannot be read, or does not parse, keeps every
/// byte, whichever edit would write it, and so do the others that edit
/// writes. The refusal names the file and says why.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_cannot_be_read_is_never_replaced() {
    use std::os::unix::fs::PermissionsExt;
    let w = world();
    let claude = w.home.join(".claude/settings.json");
    let codex = w.home.join(".codex/config.toml");
    let hooks = w.home.join(".codex/hooks.json");
    let node = started(&w).await;
    let off = node.dir().join("agents/hooks-off.json");
    let run = |command: &str| json!({"type": "command", "command": command});
    let with_hook = json!({"model": "x", "hooks": {"Stop": [{"hooks": [run("x")]}]}});
    let aside = json!([{"harness": "claude", "file": claude, "event": "Stop",
                        "matcher": null, "hook": run("x")}]);
    let whole = [
        (&claude, with_hook.to_string()),
        (&codex, "model = \"x\"\n".to_owned()),
        (&hooks, with_hook.to_string()),
        (&off, aside.to_string()),
    ];
    let opened = |file: &Path, mode: u32| {
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let edit = |harness: &str, file: &Path, more: Value| {
        let mut edit = json!({"harness": harness, "file": file});
        let more = more.as_object().unwrap().clone();
        edit.as_object_mut().unwrap().extend(more);
        edit
    };
    let mut edits = vec![];
    for (harness, settings, file) in [("claude", &claude, &claude), ("codex", &codex, &hooks)] {
        for more in [
            json!({"key": "model", "value": "y"}),
            json!({"key": "gone", "unset": true}),
        ] {
            let edit = edit(harness, settings, more);
            edits.push(("harness_edit_setting", edit, vec![settings]));
        }
        // Codex keeps each hook's switch in its settings.
        let both = match harness {
            "codex" => vec![file, settings],
            _ => vec![file],
        };
        let new = edit(harness, file, json!({"event": "Stop", "command": "y"}));
        edits.push(("harness_create_hook", new, both.clone()));
        let at = json!({"event": "Stop", "group": 0, "index": 0, "was": "x"});
        let at = edit(harness, file, at);
        let more = |parked: bool, more: Value| {
            let mut at = at.clone();
            at["parked"] = json!(parked);
            let more = more.as_object().unwrap().clone();
            at.as_object_mut().unwrap().extend(more);
            at
        };
        let timed = json!({"new_timeout": 5});
        let switch = "harness_switch_hook";
        edits.push((
            "harness_edit_hook",
            more(false, timed.clone()),
            both.clone(),
        ));
        edits.push(("harness_delete_hook", more(false, json!({})), both.clone()));
        if harness == "codex" {
            edits.push((switch, more(false, json!({"on": false})), both));
            continue;
        }
        edits.push((switch, more(false, json!({"on": false})), vec![file, &off]));
        edits.push((switch, more(true, json!({"on": true})), vec![file, &off]));
        edits.push(("harness_edit_hook", more(true, timed), vec![&off]));
        edits.push(("harness_delete_hook", more(true, json!({})), vec![&off]));
    }
    for (command, edit, needs) in &edits {
        for broken in needs {
            for why in ["utf-8", "does not read as", "Permission denied"] {
                for (file, text) in &whole {
                    put(file, text);
                }
                let mut bytes = std::fs::read(broken).unwrap();
                match why {
                    "utf-8" => bytes.push(0xe9),
                    "does not read as" => bytes.truncate(bytes.len() / 2),
                    _ => {}
                }
                std::fs::write(broken, &bytes).unwrap();
                if why == "Permission denied" {
                    opened(broken, 0o000);
                }
                let refused = node.call(command, edit.clone()).await;
                opened(broken, 0o644);
                let case = format!("{command} {edit}, {}: {why}", broken.display());
                let refused = refused.expect_err(&case);
                assert_eq!(refused.code, "harness_invalid", "{case}: {refused:?}");
                let named = broken.display().to_string();
                assert!(
                    refused.message.contains(&named) && refused.message.contains(why),
                    "{case}: {refused:?}"
                );
                for (file, text) in &whole {
                    let now = std::fs::read(file).unwrap();
                    let was = if file == broken {
                        &bytes
                    } else {
                        text.as_bytes()
                    };
                    assert_eq!(now, was, "{case}: {}", file.display());
                }
            }
        }
    }
    // Nor is what is no table of settings, or a text no one could read.
    put(&claude, r#"["mine"]"#);
    let set = json!({"key": "model", "value": "y"});
    let list = node.call("harness_edit_setting", edit("claude", &claude, set));
    assert_eq!(list.await.unwrap_err().code, "harness_invalid");
    assert_eq!(std::fs::read_to_string(&claude).unwrap(), r#"["mine"]"#);
    let text = w.home.join(".claude/CLAUDE.md");
    opened(&text, 0o000);
    let new = json!({"path": text, "text": "New.\n", "etag": ""});
    let refused = node.call("harness_write", new).await.unwrap_err();
    opened(&text, 0o644);
    assert!(refused.message.contains("Permission denied"), "{refused:?}");
    assert_eq!(std::fs::read_to_string(&text).unwrap(), "Mine.\n");

    // One that is not there is made.
    for (file, _) in &whole {
        std::fs::remove_file(file).unwrap();
    }
    for (harness, settings, file) in [("claude", &claude, &claude), ("codex", &codex, &hooks)] {
        let set = edit(harness, settings, json!({"key": "model", "value": "y"}));
        node.call("harness_edit_setting", set).await.unwrap();
        assert_eq!(settings_in(settings), json!({"model": "y"}));
        std::fs::remove_file(settings).unwrap();
        let new = edit(harness, file, json!({"event": "Stop", "command": "y"}));
        node.call("harness_create_hook", new).await.unwrap();
        let hooks = json!({"hooks": {"Stop": [{"hooks": [run("y")]}]}});
        assert_eq!(settings_in(file), hooks);
    }
    ended(node, &w).await;
}

/// An edit of a hook leaves what it does not name, and the hook at its place;
/// an empty matcher and a timeout of 0 take the hook's own away.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_of_a_hook_keeps_what_it_leaves_out() {
    let w = world();
    let claude = w.home.join(".claude/settings.json");
    let codex = w.home.join(".codex/hooks.json");
    let node = started(&w).await;
    let hook = |run: &str| json!({"type": "command", "command": run});
    for (harness, file) in [("claude", &claude), ("codex", &codex)] {
        let mut guard = hook("guard");
        guard["timeout"] = json!(10);
        let groups = json!([{"matcher": "Bash", "hooks": [guard, hook("second")]},
                            {"hooks": [hook("third")]}]);
        put(file, &json!({"hooks": {"PreToolUse": groups}}).to_string());
        let edit = |was: &str, new: Value| {
            let mut edit = json!({"harness": harness, "file": file, "event": "PreToolUse",
                                  "group": 0, "index": 0, "was": was});
            let new = new.as_object().unwrap().clone();
            edit.as_object_mut().unwrap().extend(new);
            node.call("harness_edit_hook", edit)
        };
        let mut want = json!({"hooks": {"PreToolUse": groups}});
        edit("guard", json!({"new_command": "guard -v"}))
            .await
            .unwrap();
        want["hooks"]["PreToolUse"][0]["hooks"][0]["command"] = json!("guard -v");
        assert_eq!(settings_in(file), want, "{harness}: the command alone");
        edit("guard -v", json!({"new_timeout": 5})).await.unwrap();
        want["hooks"]["PreToolUse"][0]["hooks"][0]["timeout"] = json!(5);
        assert_eq!(settings_in(file), want, "{harness}: the timeout alone");
        // Named as it is, the matcher does not move the hook either.
        edit("guard -v", json!({"new_matcher": "Bash", "new_timeout": 0}))
            .await
            .unwrap();
        want["hooks"]["PreToolUse"][0]["hooks"][0] = hook("guard -v");
        assert_eq!(settings_in(file), want, "{harness}: no timeout");
        edit("guard -v", json!({"new_matcher": ""})).await.unwrap();
        assert_eq!(
            settings_in(file)["hooks"]["PreToolUse"],
            json!([{"matcher": "Bash", "hooks": [hook("second")]},
                   {"hooks": [hook("third"), hook("guard -v")]}]),
            "{harness}: no matcher"
        );
    }

    // One that is switched off, too.
    let at = json!({"harness": "claude", "file": claude, "event": "PreToolUse",
                    "group": 0, "index": 0, "was": "second"});
    let with = |more: Value| {
        let mut at = at.clone();
        let more = more.as_object().unwrap().clone();
        at.as_object_mut().unwrap().extend(more);
        at
    };
    let switch = |more| node.call("harness_switch_hook", with(more));
    switch(json!({"on": false})).await.unwrap();
    let timed = with(json!({"parked": true, "new_timeout": 7}));
    node.call("harness_edit_hook", timed).await.unwrap();
    switch(json!({"parked": true, "on": true})).await.unwrap();
    let mut second = hook("second");
    second["timeout"] = json!(7);
    let back = json!({"matcher": "Bash", "hooks": [second]});
    let saved = settings_in(&claude);
    let groups = saved["hooks"]["PreToolUse"].as_array().unwrap();
    assert!(groups.contains(&back), "{saved:#}");
    ended(node, &w).await;
}

/// Settings hold secrets: a file kept from others stays so through an edit,
/// by a link to it too, and nothing is left beside it.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn an_edited_file_stays_as_private_as_it_was() {
    use std::os::unix::fs::PermissionsExt;
    let w = world();
    let claude = w.home.join(".claude/settings.json");
    let kept = w.home.join("dotfiles/config.toml");
    let codex = w.home.join(".codex/config.toml");
    std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
    std::fs::rename(&codex, &kept).unwrap();
    std::os::unix::fs::symlink(&kept, &codex).unwrap();
    let node = started(&w).await;
    for (harness, file, real) in [("claude", &claude, &claude), ("codex", &codex, &kept)] {
        std::fs::set_permissions(real, std::fs::Permissions::from_mode(0o600)).unwrap();
        let beside = || std::fs::read_dir(real.parent().unwrap()).unwrap().count();
        let before = beside();
        let edit = json!({"harness": harness, "file": file, "key": "model", "value": "new"});
        node.call("harness_edit_setting", edit).await.unwrap();
        let mode = std::fs::metadata(real).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{harness}");
        assert!(std::fs::read_to_string(real).unwrap().contains("new"));
        assert_eq!(beside(), before, "{harness}");
    }
    assert!(codex.symlink_metadata().unwrap().is_symlink());
    ended(node, &w).await;
}

/// What is taken out of a Codex file goes with the comments that touch it
/// and no others: not a heading above an empty line, nor what was commented
/// out there. So it is with a table saved with an entry less, a list of
/// tables, and a hook's switch.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_taken_out_takes_only_its_own_comments() {
    let w = world();
    let codex = w.home.join(".codex/config.toml");
    let hooks = w.home.join(".codex/hooks.json");
    let node = started(&w).await;
    let edit = |key: &str, value: Value| {
        let mut edit = json!({"harness": "codex", "file": codex, "key": key});
        match value {
            Value::Null => edit["unset"] = json!(true),
            value => edit["value"] = json!(value.to_string()),
        }
        node.call("harness_edit_setting", edit)
    };
    let servers = "\
# Mine.
model = \"x\"

# Servers

# [mcp_servers.old]
# command = \"old\"

# Reads the docs.
[mcp_servers.docs]
command = \"docs\"

# Not now.
# args = []

[mcp_servers.docs.env]
A = \"b\"
# The end.

[mcp_servers.mail]
command = \"mail\"
";
    let without_docs = "\
# Mine.
model = \"x\"

# Servers

# [mcp_servers.old]
# command = \"old\"

# The end.

[mcp_servers.mail]
command = \"mail\"
";
    let mail = json!({"command": "mail"});
    for (key, value) in [
        ("mcp_servers.docs", Value::Null),
        ("mcp_servers", json!({"mail": mail})),
    ] {
        put(&codex, servers);
        edit(key, value).await.unwrap();
        assert_eq!(std::fs::read_to_string(&codex).unwrap(), without_docs);
    }
    // The last line of a text is no comment, whatever it begins with.
    let text = "about = \"\"\"\n# One\n# Two\"\"\"\nmodel = \"x\"\nfast = true\n";
    put(&codex, text);
    edit("model", Value::Null).await.unwrap();
    let now = std::fs::read_to_string(&codex).unwrap();
    assert_eq!(now, text.replace("model = \"x\"\n", ""));
    // A table on one line, in one of its own.
    put(&codex, "# Mine.\n\n[a]\nb = { c = 1, d = 2 } # why\n");
    edit("a.b.d", Value::Null).await.unwrap();
    let saved = std::fs::read_to_string(&codex).unwrap();
    assert!(saved.starts_with("# Mine.\n\n[a]\nb = {"), "{saved}");
    assert_eq!(settings_in(&codex), json!({"a": {"b": {"c": 1}}}));

    // Each table of a list stays as it is written unless it changes.
    let list = "\
# Skills

# The first.
[[skills.config]]
name = \"a\" # mine
enabled = false

# The second.
[[skills.config]]
name = \"b\"

# The third.
[[skills.config]]
# Its name.
name = \"c\"
";
    let (a, b, c) = (
        json!({"name": "a", "enabled": false}),
        json!({"name": "b"}),
        json!({"name": "c"}),
    );
    for (value, want) in [
        (json!([a, b, {"name": "d"}]), list.replace("\"c\"", "\"d\"")),
        (
            json!([a, c]),
            list.replace("# The second.\n[[skills.config]]\nname = \"b\"\n\n", ""),
        ),
        (
            json!([{"name": "a"}, b, c]),
            list.replace("enabled = false\n", ""),
        ),
        (
            json!([a, b, c, {"name": "d"}]),
            format!("{list}\n[[skills.config]]\nname = \"d\"\n"),
        ),
    ] {
        put(&codex, list);
        edit("skills.config", value.clone()).await.unwrap();
        let now = std::fs::read_to_string(&codex).unwrap();
        assert_eq!(now, want, "{value}");
    }
    put(&codex, list);
    edit("skills.config", json!([])).await.unwrap();
    assert_eq!(settings_in(&codex), json!({"skills": {"config": []}}));

    put(
        &hooks,
        r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"x"}]}]}}"#,
    );
    let state = format!("[hooks.state.\"{}:stop:0:0\"]", hooks.display());
    let kept = "# What I trust\n\n";
    let after = "[tui]\ntheme = \"dark\"\n";
    put(
        &codex,
        &format!("model = \"x\"\n\n{kept}# This one.\n{state}\nenabled = false\n\n{after}"),
    );
    let gone = json!({"harness": "codex", "file": hooks, "event": "Stop", "group": 0,
                      "index": 0, "was": "x"});
    node.call("harness_delete_hook", gone).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(&codex).unwrap(),
        format!("model = \"x\"\n\n{kept}{after}")
    );
    ended(node, &w).await;
}

/// Entries that stay in a JSON file stay in their order.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_taken_out_leaves_the_order_of_the_rest() {
    let w = world();
    let claude = w.home.join(".claude/settings.json");
    let codex = w.home.join(".codex/hooks.json");
    let node = started(&w).await;
    let pretty = |v: &Value| serde_json::to_string_pretty(v).unwrap() + "\n";
    let hook = |run: &str| json!([{"hooks": [{"type": "command", "command": run}]}]);
    let all = json!({
        "model": "x", "env": {"A": "1", "B": "2", "C": "3"}, "one": {"two": 2},
        "hooks": {"Stop": hook("stop"), "PreToolUse": hook("pre"), "SessionEnd": hook("end")},
        "theme": "dark", "verbose": true,
    });
    let without = |way: &[&str]| {
        let mut v = all.clone();
        let (last, above) = way.split_last().unwrap();
        let map = above.iter().fold(&mut v, |v, name| &mut v[*name]);
        map.as_object_mut().unwrap().shift_remove(*last).unwrap();
        pretty(&v)
    };
    for (key, way) in [
        ("model", vec!["model"]),
        ("env.A", vec!["env", "A"]),
        // What it was in is empty, and goes too.
        ("one.two", vec!["one"]),
    ] {
        put(&claude, &pretty(&all));
        let unset = json!({"harness": "claude", "file": claude, "key": key, "unset": true});
        node.call("harness_edit_setting", unset).await.unwrap();
        assert_eq!(std::fs::read_to_string(&claude).unwrap(), without(&way));
    }
    for (harness, file) in [("claude", &claude), ("codex", &codex)] {
        put(file, &pretty(&all));
        let gone = json!({"harness": harness, "file": file, "event": "Stop", "group": 0,
                          "index": 0, "was": "stop"});
        node.call("harness_delete_hook", gone).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(file).unwrap(),
            without(&["hooks", "Stop"]),
            "{harness}"
        );
    }
    // The last hook takes `hooks` with it.
    let few = json!({"model": "x", "hooks": {"Stop": hook("stop")}, "a": 1, "b": 2});
    put(&claude, &pretty(&few));
    let gone = json!({"harness": "claude", "file": claude, "event": "Stop", "group": 0,
                      "index": 0, "was": "stop"});
    node.call("harness_delete_hook", gone).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(&claude).unwrap(),
        pretty(&json!({"model": "x", "a": 1, "b": 2}))
    );
    ended(node, &w).await;
}

/// TOML's single quotes hold a name as double ones do, a backslash in them as
/// it is; and a path that is not written right is told how to be.
#[tokio::test(flavor = "multi_thread")]
async fn a_name_in_single_quotes_is_taken_whole() {
    let w = world();
    let claude = w.home.join(".claude/settings.json");
    let codex = w.home.join(".codex/config.toml");
    let node = started(&w).await;
    for (harness, file, text) in [
        (
            "claude",
            &claude,
            r#"{"profiles": {"gpt-5.6": {"model": "x"}}}"#,
        ),
        ("codex", &codex, "[profiles.\"gpt-5.6\"]\nmodel = \"x\"\n"),
    ] {
        put(file, text);
        let set = |key: &str| {
            let edit = json!({"harness": harness, "file": file, "key": key, "value": "new"});
            node.call("harness_edit_setting", edit)
        };
        for key in [
            "profiles.'gpt-5.6'.model",
            "profiles.'gpt-5.7'.model",
            r"projects.'C:\a.b'.trust_level",
            r#"projects."C:\\a.c".trust_level"#,
        ] {
            set(key).await.unwrap();
        }
        let model = json!({"model": "new"});
        let trust = json!({"trust_level": "new"});
        assert_eq!(
            settings_in(file),
            json!({
                "profiles": {"gpt-5.6": model, "gpt-5.7": model},
                "projects": {r"C:\a.b": trust, r"C:\a.c": trust},
            }),
            "{harness}"
        );
        let before = std::fs::read_to_string(file).unwrap();
        for key in [
            r#"projects."C:\Users\a.b".trust_level"#,
            "profiles.'gpt-5.8.model",
        ] {
            let refused = set(key).await.unwrap_err();
            assert_eq!(refused.code, "harness_invalid", "{refused:?}");
            assert!(refused.message.contains(key), "{refused:?}");
            assert!(
                refused.message.contains("a backslash is written twice"),
                "{refused:?}"
            );
        }
        assert_eq!(std::fs::read_to_string(file).unwrap(), before);
    }
    ended(node, &w).await;
}

/// A file Ahjo could not read is named, that of the switched-off hooks too.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_could_not_be_read_is_named() {
    let w = world();
    let claude = w.home.join(".claude/settings.json");
    let codex = w.home.join(".codex/config.toml");
    let hooks = w.home.join(".codex/hooks.json");
    let node = started(&w).await;
    let off = node.dir().join("agents/hooks-off.json");
    for (harness, file) in [
        ("claude", &claude),
        ("claude", &off),
        ("codex", &codex),
        ("codex", &hooks),
    ] {
        for (bytes, why) in [
            (b"\xe9".as_slice(), "does not read as text"),
            (b"[{", "line 1"),
        ] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, bytes).unwrap();
            let asked = json!({"dir": w.dir, "harness": harness});
            let shape = node.call("harness_show_shape", asked).await.unwrap();
            let named = file.display().to_string();
            let notes = shape["notes"].as_array().unwrap();
            let told = |n: &&Value| {
                let n = n.as_str().unwrap();
                n.contains(&named) && n.contains(why)
            };
            assert_eq!(notes.iter().filter(told).count(), 1, "{named}: {notes:?}");
        }
        std::fs::remove_file(file).unwrap();
    }
    ended(node, &w).await;
}

/// An edit leaves the way a file is written: its line ends, and a link to a
/// file that is not there yet, which is made where the link leads.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_keeps_line_ends_and_links() {
    let w = world();
    let claude = w.home.join(".claude/settings.json");
    let codex = w.home.join(".codex/config.toml");
    let hooks = w.home.join(".codex/hooks.json");
    let node = started(&w).await;
    let set = |harness: &str, file: &Path, key: &str, value: Value| {
        let edit =
            json!({"harness": harness, "file": file, "key": key, "value": value.to_string()});
        node.call("harness_edit_setting", edit)
    };
    let toml = "# Mine.\r\n\r\n# a\r\nmodel = \"x\"\r\nabout = \"\"\"\r\none\r\n\"\"\"\r\n";
    put(&codex, toml);
    set("codex", &codex, "model", json!("y")).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(&codex).unwrap(),
        toml.replace("\"x\"", "\"y\"")
    );
    set("codex", &codex, "model", json!("a\nb")).await.unwrap();
    assert_eq!(
        settings_in(&codex),
        json!({"model": "a\nb", "about": "one\r\n"})
    );
    set("codex", &codex, "about", json!("two\r\n"))
        .await
        .unwrap();
    assert_eq!(settings_in(&codex)["about"], "two\r\n");
    let new = json!({"harness": "codex", "file": hooks, "event": "Stop", "command": "x"});
    put(&hooks, "{\r\n}\r\n");
    node.call("harness_create_hook", new).await.unwrap();
    put(&claude, "{\r\n  \"model\": \"x\"\r\n}\r\n");
    set("claude", &claude, "model", json!("a\nb"))
        .await
        .unwrap();
    assert_eq!(settings_in(&claude), json!({"model": "a\nb"}));
    for file in [&codex, &hooks, &claude] {
        let text = std::fs::read_to_string(file).unwrap();
        assert_eq!(text.matches('\n').count(), text.matches("\r\n").count());
    }

    #[cfg(unix)]
    for (harness, file) in [("claude", &claude), ("codex", &codex)] {
        std::fs::remove_file(file).unwrap();
        let name = file.file_name().unwrap();
        // By way of another link, and from the folder the link is in.
        std::os::unix::fs::symlink("next", file).unwrap();
        let next = file.with_file_name("next");
        std::os::unix::fs::symlink(Path::new("../dotfiles").join(name), &next).unwrap();
        set(harness, file, "model", json!("z")).await.unwrap();
        assert!(file.symlink_metadata().unwrap().is_symlink(), "{harness}");
        assert_eq!(
            settings_in(&w.home.join("dotfiles").join(name)),
            json!({"model": "z"})
        );
        std::fs::remove_file(next).unwrap();
    }
    ended(node, &w).await;
}

/// Codex's own forms are shown as the user knows them, and kept: a date as its
/// text, a timeout by its other name, a project's trust whatever its path.
/// What Codex cuts of a file is known.
#[tokio::test(flavor = "multi_thread")]
async fn what_codex_writes_its_own_way_is_shown_and_kept() {
    let w = world();
    let dir = w.srv.join("a.env/proj");
    put(&dir.join(".git/HEAD"), "ref: refs/heads/main\n");
    put(&dir.join("AGENTS.md"), &"x".repeat(40 * 1024));
    let project = dir.to_string_lossy().into_owned();
    let codex = w.home.join(".codex/config.toml");
    let hooks = w.home.join(".codex/hooks.json");
    let text = format!(
        "since = 2026-01-02\ndays = [2026-01-02, 2026-01-03]\n\n[tui]\nmade = 07:32:00\n\n\
         [projects.{project:?}]\ntrust_level = \"trusted\"\n"
    );
    put(&codex, &text);
    let hook = json!({"type": "command", "command": "x", "timeoutSec": 9});
    let in_file = |hook: &Value| json!({"hooks": {"Stop": [{"hooks": [hook]}]}});
    put(&hooks, &in_file(&hook).to_string());
    let node = started(&w).await;
    let asked = json!({"dir": dir, "harness": "codex"});
    let shape = node.call("harness_show_shape", asked).await.unwrap();
    let setting = |key: &str| {
        let all = shape["settings"].as_array().unwrap();
        let found = all.iter().find(|s| s["key"] == key);
        found.unwrap_or_else(|| panic!("{key} in {shape:#}"))["value"].clone()
    };
    let trust = format!("projects.{project}.trust_level");
    assert_eq!(setting(&trust), "trusted");
    assert_eq!(setting("since"), "2026-01-02");
    assert_eq!(setting("days"), json!(["2026-01-02", "2026-01-03"]));
    assert_eq!(setting("tui.made"), "07:32:00");
    let files = shape["instructions"].as_array().unwrap();
    let cut = files.iter().find(|i| i["bytes"] == 40 * 1024).unwrap();
    assert_eq!(cut["reads"], 32 * 1024);
    assert_eq!(shape["hooks"][0]["timeout"], 9);

    let set = |key: &str, value: Value| {
        let edit =
            json!({"harness": "codex", "file": codex, "key": key, "value": value.to_string()});
        node.call("harness_edit_setting", edit)
    };
    // Given back as they were, nothing changes; another date is a date.
    for key in ["since", "days", "tui.made", &trust] {
        set(key, setting(key)).await.unwrap();
        assert_eq!(std::fs::read_to_string(&codex).unwrap(), text, "{key}");
    }
    for (key, value, from, to) in [
        (
            "since",
            json!("2026-02-03"),
            "since = 2026-01-02",
            "since = 2026-02-03",
        ),
        ("tui", json!({"made": "08:00:00"}), "07:32:00", "08:00:00"),
        (
            "days",
            json!(["2026-01-02", "2026-01-03", "2026-01-04"]),
            "[2026-01-02, 2026-01-03]",
            "[2026-01-02, 2026-01-03, 2026-01-04]",
        ),
        (
            "since",
            json!("spring"),
            "since = 2026-01-02",
            "since = \"spring\"",
        ),
    ] {
        put(&codex, &text);
        set(key, value.clone()).await.unwrap();
        let now = std::fs::read_to_string(&codex).unwrap();
        assert_eq!(now, text.replace(from, to), "{key} = {value}");
    }

    let edit = |timeout: u64| {
        let edit = json!({"harness": "codex", "file": hooks, "event": "Stop", "group": 0,
                          "index": 0, "was": "x", "new_timeout": timeout});
        node.call("harness_edit_hook", edit)
    };
    let mut want = json!({"type": "command", "command": "x"});
    for (timeout, now) in [(5, json!(5)), (0, Value::Null)] {
        put(&hooks, &in_file(&hook).to_string());
        edit(timeout).await.unwrap();
        want.as_object_mut().unwrap().shift_remove("timeout");
        if !now.is_null() {
            want["timeout"] = now;
        }
        assert_eq!(settings_in(&hooks), in_file(&want));
    }
    ended(node, &w).await;
}

/// With the home folder shown, the user's files are also where a project's
/// would be: each is listed once, and what is in it counts once
/// (ahjo-hjo3).
#[tokio::test(flavor = "multi_thread")]
async fn the_home_folder_lists_each_file_once() {
    let w = world();
    let config = format!("[harness]\nhome = {:?}\npath = []\n", w.home);
    let node = Node::start(&[sessions::LISTING, ahjo_harness::LISTING], &config)
        .await
        .unwrap();
    for harness in HARNESSES.iter().filter(|h| h.reads).map(|h| h.id) {
        let shape = node
            .call(
                "harness_show_shape",
                json!({"harness": harness, "dir": w.home}),
            )
            .await
            .unwrap();
        for (list, key) in [("files", "path"), ("instructions", "path")] {
            let mut all: Vec<&str> = shape[list]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f[key].as_str().unwrap())
                .collect();
            all.sort_unstable();
            let mut once = all.clone();
            once.dedup();
            assert_eq!(all, once, "{harness} {list}");
        }
        let hooks = shape["hooks"].as_array().unwrap().len();
        match harness {
            "claude" => {
                assert_eq!(hooks, 1, "{shape}");
                let settings = shape["settings"].as_array().unwrap();
                let model = settings.iter().filter(|s| s["key"] == "model").count();
                assert_eq!(model, 1, "{shape}");
            }
            "codex" => assert_eq!(hooks, 2, "{shape}"),
            _ => {}
        }
    }
}
