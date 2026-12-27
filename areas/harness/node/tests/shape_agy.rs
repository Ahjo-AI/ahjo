//! What shapes an Antigravity session, read from a scratch home and
//! projects. The same rules were held against what `agy` 1.6.3 sends in its
//! first request and starts, which a test cannot.
use ahjo_testkit::{fresh_dir, node::Node, sessions};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn put(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn skill(folder: &Path, name: &str, more: &str) {
    let text = format!("---\nname: {name}\ndescription: Use it: often\n{more}---\n");
    put(&folder.join(name).join("SKILL.md"), &text);
}

fn repository(at: &Path) {
    for folder in ["objects", "refs"] {
        std::fs::create_dir_all(at.join(".git").join(folder)).unwrap();
    }
    put(&at.join(".git/HEAD"), "ref: refs/heads/main\n");
}

fn p(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// The user's `~/.gemini`, and the repository `project` with `a/b` in it.
struct World {
    home: PathBuf,
    gemini: PathBuf,
    project: PathBuf,
    dir: PathBuf,
}

fn world() -> World {
    let home = fresh_dir("ahjo-harness-agy-home");
    let above = fresh_dir("ahjo-harness-agy").canonicalize().unwrap();
    let project = above.join("proj");
    let dir = project.join("a/b");
    std::fs::create_dir_all(&dir).unwrap();
    repository(&project);
    put(&above.join("AGENTS.md"), "Above the repository.\n");
    put(&project.join("AGENTS.md"), "See @[the rest](more.md).\n");
    put(&project.join("more.md"), "More.\n");
    put(&project.join("a/GEMINI.md"), "Between.\n");
    put(&project.join("a/CLAUDE.md"), "Another's.\n");
    put(&dir.join("AGENTS.md"), "Here.\n");
    let gemini = home.join(".gemini");
    put(&gemini.join("config/.migrated"), "");
    put(&gemini.join("GEMINI.md"), "Mine.\n");
    put(&gemini.join("config/AGENTS.md"), "Mine too.\n");
    skill(&gemini.join("config/skills"), "both", "");
    skill(&gemini.join("config/skills"), "tidy", "");
    World {
        home,
        gemini,
        project,
        dir,
    }
}

async fn shape(w: &World, dir: &Path) -> Value {
    let config = format!("[harness]\nhome = {:?}\npath = []\n", w.home);
    let node = Node::start(&[sessions::LISTING, ahjo_harness::LISTING], &config)
        .await
        .unwrap();
    let ask = json!({"dir": p(dir), "harness": "Antigravity"});
    node.call("harness_show_shape", ask).await.unwrap()
}

/// Of each in `list` its path and how it loads.
fn stand(v: &Value, list: &str) -> Vec<(String, String)> {
    let items = v[list].as_array().unwrap().iter();
    let text = |v: &Value| v.as_str().unwrap().to_owned();
    items
        .map(|i| (text(&i["path"]), text(&i["load"])))
        .collect()
}

fn want(of: &[(PathBuf, &str)]) -> Vec<(String, String)> {
    of.iter()
        .map(|(path, stands)| (p(path), (*stands).to_owned()))
        .collect()
}

/// Why the one at `path` stands as it does.
fn why<'a>(v: &'a Value, list: &str, path: &Path) -> &'a str {
    let mut items = v[list].as_array().unwrap().iter();
    let item = items.find(|i| i["path"] == p(path)).unwrap();
    item["why"].as_str().unwrap()
}

fn fact<'a>(v: &'a Value, about: &str, mode: &str) -> &'a Value {
    let mut all = v["facts"].as_array().unwrap().iter();
    let holds = |f: &&Value| {
        let modes = f["modes"].as_array();
        f["about"] == about && modes.is_none_or(|modes| modes.contains(&json!(mode)))
    };
    all.find(holds).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn rules_come_from_the_user_and_from_the_root_of_the_repository_down() {
    let w = world();
    let rules = w.dir.join(".agents/rules");
    let rule = |name: &str, front: &str| {
        put(&rules.join(name), &format!("---\n{front}\n---\nA rule.\n"));
    };
    rule("always.md", "trigger: always_on");
    rule("broken.md", "trigger: always_on\ndescription: `x` is meant");
    rule(
        "model.md",
        "trigger: model_decision\ndescription: Sometimes",
    );
    rule("typed.md", "trigger: glob\nglobs: *.ts");
    put(&rules.join("plain.md"), "No front matter.\n");
    let v = shape(&w, &w.dir).await;
    assert_eq!(v["root"], p(&w.project));
    assert_eq!(
        stand(&v, "instructions"),
        want(&[
            (w.gemini.join("GEMINI.md"), "start"),
            (w.gemini.join("config/AGENTS.md"), "start"),
            (w.project.join("AGENTS.md"), "start"),
            (w.project.join("more.md"), "start"),
            (w.project.join("a/GEMINI.md"), "start"),
            (w.dir.join("AGENTS.md"), "start"),
            (rules.join("always.md"), "start"),
            (rules.join("broken.md"), "off"),
            (rules.join("model.md"), "later"),
            (rules.join("plain.md"), "off"),
            (rules.join("typed.md"), "later"),
        ])
    );
    assert_eq!(
        v["instructions"][3]["from"],
        p(&w.project.join("AGENTS.md"))
    );
    let typed = why(&v, "instructions", &rules.join("typed.md"));
    assert_eq!(typed, "when the agent touches *.ts");

    // A repository inside it is a project of its own.
    repository(&w.dir);
    let v = shape(&w, &w.dir).await;
    assert_eq!(v["root"], p(&w.dir));
    let project = &stand(&v, "instructions")[2..4];
    let here = [w.dir.join("AGENTS.md"), rules.join("always.md")];
    assert_eq!(project, want(&here.map(|path| (path, "start"))));

    // Without a repository there is the folder alone.
    let v = shape(&w, w.project.parent().unwrap()).await;
    assert_eq!(v["root"], Value::Null);
    assert_eq!(stand(&v, "instructions").len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_rule_is_cut_and_the_largest_give_way_when_all_are_too_long() {
    let w = world();
    put(&w.dir.join("AGENTS.md"), &"ä".repeat(12_001));
    let v = shape(&w, &w.dir).await;
    let long = w.dir.join("AGENTS.md");
    let of = |v: &Value, path: &Path| {
        let all = stand(v, "instructions");
        all.into_iter().find(|(at, _)| *at == p(path)).unwrap().1
    };
    assert_eq!(why(&v, "instructions", &long), "cut after 24,000 bytes");
    put(&w.project.join("a/GEMINI.md"), &"b".repeat(20_000));
    put(&w.gemini.join("GEMINI.md"), &"c".repeat(20_000));
    let v = shape(&w, &w.dir).await;
    // The user's own gives way first, though the project's are larger.
    let between = w.project.join("a/GEMINI.md");
    assert_eq!(of(&v, &w.gemini.join("GEMINI.md")), "later");
    assert_eq!(of(&v, &w.gemini.join("config/AGENTS.md")), "start");
    assert_eq!((&*of(&v, &long), &*of(&v, &between)), ("start", "start"));

    // Then all of the user's, and only then the project's largest.
    put(&w.project.join("AGENTS.md"), &"d".repeat(23_000));
    let v = shape(&w, &w.dir).await;
    for (path, load) in [
        (w.gemini.join("GEMINI.md"), "later"),
        (w.gemini.join("config/AGENTS.md"), "later"),
        (w.project.join("AGENTS.md"), "start"),
        (between, "start"),
        (long, "later"),
    ] {
        assert_eq!(of(&v, &path), load, "{path:?}");
    }
}

/// The line break between two rules counts as well.
#[tokio::test(flavor = "multi_thread")]
async fn rules_fill_the_shared_bytes_to_the_last() {
    let w = world();
    for (at, size) in [("AGENTS.md", 20_000), ("a/GEMINI.md", 20_000)] {
        put(&w.project.join(at), &"b".repeat(size));
    }
    std::fs::remove_file(w.gemini.join("config/AGENTS.md")).unwrap();
    std::fs::remove_file(w.gemini.join("GEMINI.md")).unwrap();
    let last = w.dir.join("AGENTS.md");
    for (size, all) in [(19_998, true), (19_999, false)] {
        put(&last, &"c".repeat(size));
        let v = shape(&w, &w.dir).await;
        let stand = stand(&v, "instructions");
        assert_eq!(stand.iter().all(|(_, load)| load == "start"), all, "{size}");
    }
    // Of two as large the first by its path gives way.
    put(&w.project.join("AGENTS.md"), "Short.\n");
    let rule = w.project.join("a/.agents/rules/one.md");
    let text = format!("---\ntrigger: always_on\n---\n{}", "d".repeat(20_000));
    put(&rule, &text);
    let v = shape(&w, &w.dir).await;
    let late = stand(&v, "instructions").into_iter();
    let late: Vec<String> = late
        .filter(|(_, load)| load == "later")
        .map(|one| one.0)
        .collect();
    assert_eq!(late, [p(&rule)]);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_file_with_two_names_goes_by_the_one_that_agy_uses() {
    use std::os::unix::fs::symlink;
    let w = world();
    let rule = w.dir.join(".agents/rules/one.md");
    put(&rule, "---\ntrigger: always_on\n---\nA rule.\n");
    let project = w.project.join("AGENTS.md");
    std::fs::remove_file(&project).unwrap();
    symlink(&rule, &project).unwrap();
    // The user's own is the file the project has too.
    let mine = w.gemini.join("GEMINI.md");
    std::fs::remove_file(&mine).unwrap();
    symlink(w.project.join("a/GEMINI.md"), &mine).unwrap();
    let v = shape(&w, &w.dir).await;
    let stand = stand(&v, "instructions");
    let load = |path: &Path| {
        let found = stand.iter().find(|(at, _)| *at == p(path));
        found.map(|(_, load)| &**load)
    };
    assert_eq!(load(&rule), Some("start"));
    assert_ne!(load(&project), Some("start"));
    assert_eq!(load(&w.project.join("a/GEMINI.md")), Some("start"));
    assert_eq!(load(&mine), Some("off"));
    let said = why(&v, "instructions", &mine);
    assert!(said.contains("the same file as"), "{said}");

    // In the user's own folder it is sent as theirs and as the project's.
    let v = shape(&w, &w.gemini.join("config")).await;
    let own = p(&w.gemini.join("config/AGENTS.md"));
    let sent = self::stand(&v, "instructions");
    let sent = sent
        .iter()
        .filter(|(at, load)| *at == own && load == "start");
    assert_eq!(sent.count(), 2, "{v:#}");

    // One whose file is not in the repository is sent as the user's, too.
    let shared = w.gemini.join("config/AGENTS.md");
    let linked = w.project.join("GEMINI.md");
    symlink(&shared, &linked).unwrap();
    let v = shape(&w, &w.dir).await;
    let stand = self::stand(&v, "instructions");
    for path in [&shared, &linked] {
        assert!(stand.contains(&(p(path), "start".into())), "{stand:#?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repository_is_looked_for_in_twenty_folders() {
    let w = world();
    let last = (0..19).fold(w.project.clone(), |at, _| at.join("d"));
    std::fs::create_dir_all(last.join("d")).unwrap();
    assert_eq!(shape(&w, &last).await["root"], p(&w.project));
    assert_eq!(shape(&w, &last.join("d")).await["root"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn servers_agy_drops_are_not_shown_on() {
    let w = world();
    let file = w.gemini.join("config/mcp_config.json");
    let one = |more: &str| format!(r#""command": "x", {more}"#);
    let all = [
        (
            "good",
            one(r#""tools": {"a": {}}, "authProviderType": "google_credentials""#),
        ),
        ("tools", one(r#""tools": {"a": 1}"#)),
        ("auth", one(r#""authProviderType": "other""#)),
    ];
    let all = all.map(|(name, body)| format!("\"{name}\": {{{body}}}"));
    let text = format!("{{\"mcpServers\": {{{}}}}}", all.join(","));
    put(&file, &text);
    let v = shape(&w, &w.dir).await;
    let on: Vec<(&str, bool)> = v["servers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["name"].as_str().unwrap(), s["on"] == true))
        .collect();
    assert_eq!(on, [("good", true), ("tools", false), ("auth", false)]);
    put(&file, &format!("{text} // the end"));
    let v = shape(&w, &w.dir).await;
    assert_eq!(v["servers"], json!([]));
    assert!(v["notes"].to_string().contains(&p(&file)), "{v:#}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_skill_of_a_name_is_used_and_one_of_a_plugin_that_is_off_is_not() {
    let w = world();
    let config = w.gemini.join("config");
    let (own, theirs) = (
        w.gemini.join("antigravity-cli/skills"),
        w.home.join(".agents/skills"),
    );
    skill(&own, "quiet", "disable-model-invocation: true\n");
    skill(&theirs, "quiet", "");
    skill(&w.project.join(".agents/skills"), "both", "");
    skill(&w.dir.join("_agents/skills"), "both", "");
    // A copy beside it goes first: `-` comes before `/`.
    let copy = theirs.join("spare-old/SKILL.md");
    put(&copy, "---\nname: spare\ndescription: a # b\n---\n");
    let odd = "---\nname: spare\ndescription: x\ndisable-model-invocation: maybe\n---\n";
    put(&own.join("odd/SKILL.md"), odd);
    let spare = "---\nname: spare\ndescription: x\n---\n";
    put(&theirs.join("spare/SKILL.md"), spare);
    skill(&theirs, "wait", "disable-model-invocation: 'Yes' # c\n");
    put(
        &w.dir.join(".agents/skills/tidy/SKILL.md"),
        "No front matter.\n",
    );
    for name in ["on", "off"] {
        let plugin = config.join("plugins").join(name);
        put(&plugin.join("plugin.json"), "{\"name\": \"x\"}");
        skill(&plugin.join("skills"), "both", "");
    }
    let switch = config.join("config.json");
    put(&switch, "{\"plugins\": {\"off\": {\"enabled\": false}}}");
    let v = shape(&w, &w.dir).await;
    let of = |folder: PathBuf, load| (folder.join("SKILL.md"), load);
    let off = config.join("plugins/off/skills/both");
    assert_eq!(
        stand(&v, "skills"),
        want(&[
            of(own.join("quiet"), "later"),
            of(w.project.join(".agents/skills/both"), "start"),
            of(w.dir.join("_agents/skills/both"), "off"),
            of(config.join("skills/both"), "off"),
            of(config.join("skills/tidy"), "start"),
            of(theirs.join("quiet"), "off"),
            of(theirs.join("spare-old"), "start"),
            of(theirs.join("spare"), "off"),
            of(theirs.join("wait"), "later"),
            of(own.join("odd"), "off"),
            of(w.dir.join(".agents/skills/tidy"), "off"),
            of(off.clone(), "off"),
            of(config.join("plugins/on/skills/both"), "start"),
        ])
    );
    assert_eq!(v["skills"][1]["description"], "Use it: often");
    assert_eq!(v["skills"][6]["description"], "a");
    assert_eq!(
        why(&v, "skills", &own.join("quiet/SKILL.md")),
        "only when asked for by name"
    );
    let said = why(&v, "skills", &off.join("SKILL.md"));
    assert!(said.contains(&p(&switch)), "{said}");

    // One switch that makes no sense and none counts; a manifest that makes
    // none, and the plugin is out.
    put(
        &switch,
        "{\"plugins\": {\"off\": {\"enabled\": false}, \"on\": 1}}",
    );
    let manifest = config.join("plugins/on/plugin.json");
    put(&manifest, "{\"name\": \"x\", \"version\": 1}");
    let v = shape(&w, &w.dir).await;
    assert!(stand(&v, "skills").contains(&(p(&off.join("SKILL.md")), "start".into())));
    let on = config.join("plugins/on/skills/both/SKILL.md");
    let said = why(&v, "skills", &on);
    assert!(said.contains(&p(&manifest)), "{said}");
    assert!(v["notes"].to_string().contains(&p(&switch)), "{v:#}");

    // In the home folder the user's own are the project's, and listed once.
    let v = shape(&w, &w.home).await;
    let skills = stand(&v, "skills");
    let mine = p(&copy);
    let times = skills.iter().filter(|(path, _)| *path == mine).count();
    assert_eq!(times, 1, "{v:#}");
}

/// A plugin with a skill, a rule, a hook and a server.
fn plugin(at: &Path, manifest: &str, skill_text: &str) {
    put(&at.join("plugin.json"), manifest);
    skill(&at.join("skills"), "same", skill_text);
    put(
        &at.join("rules/r.md"),
        "---\ntrigger: always_on\n---\nRule.\n",
    );
    let hook = json!({"h": {"Stop": [{"command": "x"}]}});
    put(&at.join("hooks.json"), &hook.to_string());
    let server = json!({"mcpServers": {"m": {"command": "x", "oauth": {"scopes": ["a"]}}}});
    put(&at.join("mcp_config.json"), &server.to_string());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_of_the_project_takes_the_place_of_the_users_of_its_name() {
    let w = world();
    let (mine, theirs) = (
        w.gemini.join("config/plugins/mine"),
        w.project.join(".agents/plugins/theirs"),
    );
    let deeper = w.dir.join(".agents/plugins/deeper");
    for at in [&mine, &theirs, &deeper] {
        plugin(at, r#"{"name": "one"}"#, "");
    }
    let v = shape(&w, &w.dir).await;
    let loads = |v: &Value, list: &str, at: &Path| -> bool {
        let mut all = v[list].as_array().unwrap().iter();
        let of = |i: &&Value| {
            let path = i["path"].as_str().or_else(|| i["file"].as_str()).unwrap();
            Path::new(path).starts_with(at)
        };
        let one = all.find(of).unwrap();
        one["load"] == "start" || one["on"] == true
    };
    let lists = ["skills", "instructions", "hooks", "servers"];
    for list in lists {
        assert!(loads(&v, list, &theirs), "{list} {v:#}");
        assert!(!loads(&v, list, &mine), "{list} {v:#}");
        assert!(!loads(&v, list, &deeper), "{list} {v:#}");
    }
    // Of two in one folder a copy goes first, as `-` comes before `/`.
    let copy = w.project.join(".agents/plugins/theirs-old");
    plugin(&copy, r#"{"name": "one"}"#, "");
    let of_copy = shape(&w, &w.dir).await;
    assert!(loads(&of_copy, "skills", &copy) && !loads(&of_copy, "skills", &theirs));
    std::fs::remove_dir_all(&copy).unwrap();
    // Its server is started all the same.
    let server = |v: &Value, at: &Path| {
        let mut all = v["servers"].as_array().unwrap().iter();
        let file = p(&at.join("mcp_config.json"));
        all.find(|s| s["file"] == file).unwrap()["why"].to_string()
    };
    let said = server(&v, &mine);
    assert!(
        said.contains("starts it") && said.contains(&p(&theirs)),
        "{said}"
    );
    assert!(!server(&v, &deeper).contains("starts it"));

    // Of other names each counts, and a skill that is the same in two only once.
    plugin(&mine, "{}", "");
    plugin(
        &deeper,
        r#"{"name": "two", "skills": "./skills/"}"#,
        "license: MIT\n",
    );
    let v = shape(&w, &w.dir).await;
    for list in &lists[1..] {
        assert!(loads(&v, list, &mine) && loads(&v, list, &deeper), "{list}");
    }
    let of = |at: &Path, load| (p(&at.join("skills/same/SKILL.md")), String::from(load));
    let skills = stand(&v, "skills");
    let skills: Vec<_> = skills
        .iter()
        .filter(|(at, _)| at.contains("/plugins/"))
        .collect();
    let both = [of(&theirs, "start"), of(&deeper, "start"), of(&mine, "off")];
    assert_eq!(skills, both.iter().collect::<Vec<_>>());
    // Their rules go before the project's own, the user's plugins first.
    let rules = stand(&v, "instructions").into_iter().map(|(path, _)| path);
    let rules: Vec<_> = rules.filter(|path| !path.ends_with("more.md")).collect();
    let first = rules.iter().position(|path| path.contains("/plugins/"));
    let mut order: Vec<_> = [&mine, &theirs, &deeper]
        .iter()
        .map(|at| p(&at.join("rules/r.md")))
        .collect();
    order.push(p(&w.project.join("AGENTS.md")));
    assert_eq!(rules[first.unwrap()..][..4], order, "{rules:#?}");

    // The user's manifest says for both folders of one name whether they are off.
    let namesake = w.gemini.join("config/plugins/theirs");
    plugin(&namesake, r#"{"name": "three", "disabled": true}"#, "");
    let v = shape(&w, &w.dir).await;
    let said = why(&v, "skills", &theirs.join("skills/same/SKILL.md"));
    assert!(said.contains(&p(&namesake.join("plugin.json"))), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_switched_off_by_name_is_off_everywhere_and_a_bad_file_counts_for_nothing() {
    let w = world();
    let shared = w.gemini.join("config/hooks.json");
    let say = |word: &str| json!([{"type": "command", "command": word}]);
    let tool = json!([
        {"matcher": "run_command", "hooks": say("guard")},
        {"matcher": "*_command", "hooks": say("glob")}
    ]);
    put(
        &shared,
        &json!({
            "one": {"sessionstart": say("one"), "PreToolUse": tool, "Never": say("never")},
            "two": {"Stop": say("two")}
        })
        .to_string(),
    );
    let project = w.project.join(".agents/hooks.json");
    let off = json!({"two": {"enabled": false}, "three": {"PreToolUse": say("flat")}});
    put(&project, &off.to_string());
    let bad = json!({"four": {"Stop": say("four"), "SessionStart": say("")}});
    put(&w.dir.join(".agents/hooks.json"), &bad.to_string());
    let v = shape(&w, &w.dir).await;
    let mut hooks: Vec<(&str, bool, &str)> = vec![];
    for hook in v["hooks"].as_array().unwrap() {
        let run = hook["run"].as_str().unwrap();
        // One that is on says nothing more: the page takes a word for doubt.
        assert_eq!(hook["on"] == true, hook["note"].is_null(), "{hook:#}");
        let note = hook["note"].as_str().unwrap_or_default();
        hooks.push((run, hook["on"] == true, note));
    }
    hooks.sort_unstable();
    let switched = format!("two is switched off in {}", p(&project));
    let spoiled = "agy passes the whole file by: an entry in it is not a hook";
    assert_eq!(
        hooks,
        [
            ("", false, spoiled),
            ("flat", false, "it runs only inside a group with a matcher"),
            ("four", false, spoiled),
            (
                "glob",
                false,
                "agy cannot read its matcher, so it never runs"
            ),
            ("guard", true, ""),
            ("never", false, "Antigravity has no such event"),
            ("one", true, ""),
            ("two", false, &switched),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_is_told_of_by_the_users_file_else_by_the_projects_last() {
    let w = world();
    let servers = |file: &Path, of: &[(&str, bool)]| {
        let of: serde_json::Map<String, Value> = of
            .iter()
            .map(|(name, off)| {
                let args = ["--key", "wren"];
                let one =
                    json!({"command": "beds", "args": args, "env": {"K": "wren"}, "disabled": off});
                ((*name).to_owned(), one)
            })
            .collect();
        // Comments and a last comma are taken in these files alone.
        let text = json!(of).to_string();
        put(file, &format!("// Mine.\n{{\"mcpServers\": {text},}}"));
    };
    let shared = w.gemini.join("config/mcp_config.json");
    let (root, here) = (
        w.project.join(".agents/mcp_config.json"),
        w.dir.join(".agents/mcp_config.json"),
    );
    servers(&shared, &[("a", false), ("b", true)]);
    servers(&root, &[("c", false), ("d", true)]);
    servers(
        &here,
        &[("a", true), ("b", false), ("c", true), ("d", false)],
    );
    let v = shape(&w, &w.dir).await;
    let mut on: Vec<(&str, &str)> = vec![];
    for server in v["servers"].as_array().unwrap() {
        if server["on"] == true {
            on.push((
                server["name"].as_str().unwrap(),
                server["file"].as_str().unwrap(),
            ));
        } else {
            assert!(server["why"].is_string(), "{server:#}");
        }
    }
    assert_eq!(on, [("a", &*p(&shared)), ("d", &*p(&root))]);
    assert!(!v.to_string().contains("wren"), "{v:#}");

    // One with a value of the wrong type is dropped and takes no name.
    put(
        &shared,
        r#"{"mcpServers": {"d": {"command": "x", "env": {"PORT": 80}}}}"#,
    );
    let v = shape(&w, &w.dir).await;
    let of_d = |v: &Value| -> Vec<(bool, String)> {
        let all = v["servers"].as_array().unwrap().iter();
        all.filter(|s| s["name"] == "d")
            .map(|s| (s["on"] == true, s["file"].as_str().unwrap().to_owned()))
            .collect()
    };
    assert_eq!(
        of_d(&v),
        [(false, p(&shared)), (true, p(&root)), (false, p(&here))]
    );
    // The empty file that agy leaves is no fault.
    put(&shared, "");
    let v = shape(&w, &w.dir).await;
    let notes = v["notes"].to_string();
    assert!(!notes.contains("mcp_config.json"), "{notes}");
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_and_trust_say_what_they_rest_on_and_what_is_not_read_is_said() {
    let w = world();
    let own = w.gemini.join("antigravity-cli");
    let file = own.join("settings.json");
    let said = json!({
        "model": "Gemini 4 Argon (High)",
        "colorScheme": "dark",
        "trustedWorkspaces": [p(&w.dir)],
        "customModelsConfig": {"apiKey": "wren"}
    });
    put(&file, &said.to_string());
    put(&own.join("hooks.json"), "{}");
    put(&w.gemini.join("config/hooks.json"), "{\"a\": wren");
    let switches = w.gemini.join("config/config.json");
    std::fs::write(&switches, b"{\"x\": \"\xe4\"}").unwrap();
    let v = shape(&w, &w.dir).await;
    // What a reader says itself is never taken for a secret.
    let hidden = |f: &Value| {
        f["why"]
            .as_str()
            .is_some_and(|why| why.contains("not shown)"))
    };
    assert!(!v["facts"].as_array().unwrap().iter().any(hidden), "{v:#}");
    let model = fact(&v, "model", "headless");
    assert_eq!(model["value"], "Gemini 4 Argon (High)");
    assert_eq!(model["from"], p(&file));
    assert_eq!(fact(&v, "trust", "headless")["value"], "not needed");
    assert_eq!(fact(&v, "trust", "interactive")["value"], "trusted");
    assert_eq!(fact(&v, "trust", "relay")["basis"], "inferred");
    assert_eq!(fact(&v, "mode", "interactive")["basis"], "unknown");
    let keys = v["settings"].as_array().unwrap().iter();
    assert!(keys.clone().all(|s| s["key"] != "colorScheme"), "{v:#}");
    for (path, what) in [
        (own.join("hooks.json"), "is not read"),
        (w.gemini.join("config/hooks.json"), "JSON"),
        (switches, "text"),
    ] {
        let mut notes = v["notes"].as_array().unwrap().iter();
        let of = |note: &Value| {
            let note = note.as_str().unwrap();
            note.contains(&p(&path)) && note.contains(what)
        };
        assert!(notes.any(of), "{what}: {v:#}");
    }
    assert!(!v.to_string().contains("wren"), "{v:#}");
    for list in ["instructions", "skills", "hooks", "settings", "servers"] {
        for item in v[list].as_array().unwrap() {
            assert!(item["basis"].is_string(), "{item:#}");
        }
    }

    // Without the file nothing rests on it.
    std::fs::remove_file(&file).unwrap();
    let v = shape(&w, &w.dir).await;
    assert_eq!(fact(&v, "model", "headless")["basis"], "unknown");
    assert_eq!(fact(&v, "trust", "interactive")["value"], "not decided");
    assert!(!v["facts"].to_string().contains(&p(&file)), "{v:#}");
}

/// A `.agents` that leads out of the repository brings its two rules alone.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_project_folder_that_leads_out_brings_only_its_instructions() {
    let w = world();
    let away = w.project.parent().unwrap().join("away");
    put(&away.join("AGENTS.md"), "Shared.\n");
    put(
        &away.join("rules/r.md"),
        "---\ntrigger: always_on\n---\nA rule.\n",
    );
    skill(&away.join("skills"), "far", "");
    let link = w.dir.join(".agents");
    std::os::unix::fs::symlink(&away, &link).unwrap();
    let v = shape(&w, &w.dir).await;
    let rules = stand(&v, "instructions");
    assert!(rules.contains(&(p(&link.join("AGENTS.md")), "start".into())));
    assert!(!v.to_string().contains("r.md") && !v.to_string().contains("far"));
    assert!(v["notes"].to_string().contains(&p(&link)), "{v:#}");
}
