//! What shapes a Freehand session, read from a scratch home and projects.
//! The same rules were held against what freehand-ai 0.1.5 sends in its
//! first request, which a test cannot start.
use ahjo_testkit::{fresh_dir, node::Node, sessions};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn put(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn skill(folder: &Path, name: &str, more: &str) -> String {
    let file = folder.join(name).join("SKILL.md");
    put(
        &file,
        &format!("---\nname: {name}\ndescription: >\n  Two\n  lines.\n{more}---\n"),
    );
    p(&file)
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

struct World {
    home: PathBuf,
    /// `<above>/AGENTS.md`, the repository `<above>/proj` and in it `a/b`.
    above: PathBuf,
    project: PathBuf,
    dir: PathBuf,
}

/// `trust` is what the user said, by folder under `above` (`.`: itself).
fn world(trust: &[(&str, &str)]) -> World {
    let home = fresh_dir("ahjo-harness-freehand-home");
    let above = fresh_dir("ahjo-harness-freehand").canonicalize().unwrap();
    let project = above.join("proj");
    let dir = project.join("a/b");
    std::fs::create_dir_all(&dir).unwrap();
    repository(&project);
    put(&above.join("AGENTS.md"), "Above the repository.\n");
    put(&project.join("AGENTS.md"), "The project's.\n");
    put(&project.join("CLAUDE.md"), "Another's.\n");
    put(&project.join("a/CLAUDE.md"), "Between.\n");
    put(&dir.join("AGENTS.md"), &"ä".repeat(40_001));
    put(&dir.join("below/AGENTS.md"), "Never read.\n");
    let own = home.join(".freehand");
    put(&own.join("AGENTS.md"), "Mine.\n");
    skill(&own.join("skills"), "tidy", "");
    skill(&own.join("skills"), "both", "");
    skill(
        &own.join("skills"),
        "quiet",
        "disable-model-invocation: Yes\n",
    );
    skill(&project.join(".agents/skills"), "both", "");
    skill(&project.join("a/.agents/skills"), "between", "");
    skill(&dir.join(".agents/skills"), "both", "");
    skill(&dir.join(".freehand/skills"), "both", "");
    let projects: serde_json::Map<String, Value> = trust
        .iter()
        .map(|(folder, said)| {
            // Freehand looks for the exact text, so none ends in `/.`.
            let folder: PathBuf = above.join(folder).components().collect();
            (p(&folder), json!(said))
        })
        .collect();
    put(
        &own.join("config.json"),
        &json!({
            "model": "one",
            "reasoning_effort": "high",
            "theme": "dark",
            "model_options": {"one": {"reasoning_effort": "low"}, "two": {"context_window": 5}},
            "request_extra": {"headers": {"X-Team": "wren"}},
            "projects": projects,
            "hooks": {
                "post_turn": "echo turn",
                "pre_bash": [{"command": "guard", "timeout_s": 500}, {"nothing": 1}],
                "session_end": "echo end"
            },
            "mcp_servers": {
                "beds": {"command": "beds-mcp", "args": ["--fast"]},
                "empty": {"args": []},
                "listed": {"command": ["npx", "x"]}
            }
        })
        .to_string(),
    );
    World {
        home,
        above,
        project,
        dir,
    }
}

async fn shape(w: &World, dir: &Path, harness: &str) -> Value {
    let config = format!("[harness]\nhome = {:?}\npath = []\n", w.home);
    let node = Node::start(&[sessions::LISTING, ahjo_harness::LISTING], &config)
        .await
        .unwrap();
    node.call(
        "harness_show_shape",
        json!({"dir": p(dir), "harness": harness}),
    )
    .await
    .unwrap()
}

/// `path load` of each in `list`, with the modes that holds in.
fn stand(v: &Value, list: &str) -> Vec<(String, String)> {
    let items = v[list].as_array().unwrap().iter();
    items
        .map(|i| {
            let mut stands = i["load"].as_str().unwrap().to_owned();
            for mode in i["modes"].as_array().into_iter().flatten() {
                stands = format!("{stands} {}", mode.as_str().unwrap());
            }
            (i["path"].as_str().unwrap().to_owned(), stands)
        })
        .collect()
}

fn want(of: &[(PathBuf, &str)]) -> Vec<(String, String)> {
    of.iter()
        .map(|(path, stands)| (p(path), (*stands).to_owned()))
        .collect()
}

fn facts<'a>(v: &'a Value, about: &str) -> Vec<&'a Value> {
    let all = v["facts"].as_array().unwrap().iter();
    all.filter(|f| f["about"] == about).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_trusted_project_gives_a_file_a_folder_from_its_root_and_its_skills_go_first() {
    let w = world(&[("proj", "trusted")]);
    let own = w.home.join(".freehand");
    // A copy beside it goes first: folders are sorted by name.
    let copy = own.join("skills/tidy.bak/SKILL.md");
    put(&copy, "---\nname: tidy\ndescription: a\x0cb: c\n---\n");
    let v = shape(&w, &w.dir, "Freehand").await;
    assert_eq!(v["root"], p(&w.project));
    assert_eq!(
        stand(&v, "instructions"),
        want(&[
            (own.join("AGENTS.md"), "start"),
            (w.project.join("AGENTS.md"), "start"),
            (w.project.join("CLAUDE.md"), "off"),
            (w.project.join("a/CLAUDE.md"), "start"),
            (w.dir.join("AGENTS.md"), "start"),
        ])
    );
    assert_eq!(v["instructions"][4]["why"], "cut after 40,000 characters");
    // None from a folder between the root and this one.
    assert_eq!(
        stand(&v, "skills"),
        want(&[
            (w.dir.join(".freehand/skills/both/SKILL.md"), "start"),
            (w.dir.join(".agents/skills/both/SKILL.md"), "off"),
            (w.project.join(".agents/skills/both/SKILL.md"), "off"),
            (copy, "start"),
            (own.join("skills/tidy/SKILL.md"), "off"),
            (own.join("skills/quiet/SKILL.md"), "later"),
            (own.join("skills/both/SKILL.md"), "off"),
        ])
    );
    assert_eq!(v["skills"][0]["description"], "Two lines.");
    assert_eq!(v["skills"][3]["description"], "a");
    assert_eq!(facts(&v, "trust").len(), 1);
    assert_eq!(facts(&v, "trust")[0]["value"], "trusted");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_trust_the_users_own_files_are_what_a_session_gets() {
    let w = world(&[(".", "trusted"), ("proj", "untrusted")]);
    let own = w.home.join(".freehand");
    let v = shape(&w, &w.dir, "freehand").await;
    let on = |v: &Value, list: &str| -> Vec<(String, String)> {
        let all = stand(v, list).into_iter();
        all.filter(|(_, stands)| stands == "start").collect()
    };
    assert_eq!(
        on(&v, "instructions"),
        want(&[(own.join("AGENTS.md"), "start")])
    );
    // What is left out takes no name from the user's own skill.
    assert_eq!(
        on(&v, "skills"),
        want(&[
            (own.join("skills/tidy/SKILL.md"), "start"),
            (own.join("skills/both/SKILL.md"), "start"),
        ])
    );
    let why = v["instructions"][1]["why"].as_str().unwrap();
    assert!(why.contains(&p(&own.join("config.json"))), "{why}");

    // A repository inside it has its own say, and nobody has said it: `-p`
    // goes on without, a terminal asks.
    repository(&w.dir);
    let v = shape(&w, &w.dir, "freehand").await;
    assert_eq!(v["root"], p(&w.dir));
    assert_eq!(
        stand(&v, "instructions"),
        want(&[
            (own.join("AGENTS.md"), "start"),
            (w.dir.join("AGENTS.md"), "off headless"),
        ])
    );
    let said: Vec<(&Value, &Value)> = facts(&v, "trust")
        .into_iter()
        .map(|f| (&f["value"], &f["modes"]))
        .collect();
    assert_eq!(
        said,
        [
            (&json!("not decided"), &Value::Null),
            (&Value::Null, &json!(["interactive"])),
            (&json!("trusted"), &json!(["relay"])),
        ]
    );

    // Outside a repository the folder itself is what is trusted.
    let v = shape(&w, &w.above, "freehand").await;
    assert_eq!(v["root"], Value::Null);
    assert_eq!(
        stand(&v, "instructions"),
        want(&[
            (own.join("AGENTS.md"), "start"),
            (w.above.join("AGENTS.md"), "start"),
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn hooks_settings_and_servers_come_from_the_users_file_alone() {
    let w = world(&[]);
    let v = shape(&w, &w.dir, "freehand").await;
    let hooks: Vec<(&str, &str, bool, &Value)> = v["hooks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| {
            (
                h["event"].as_str().unwrap(),
                h["run"].as_str().unwrap(),
                h["on"].as_bool().unwrap(),
                &h["timeout"],
            )
        })
        .collect();
    assert_eq!(
        hooks,
        [
            ("pre_bash", "guard", true, &json!(120)),
            ("pre_bash", "", false, &json!(15)),
            ("post_turn", "echo, and 1 more word", true, &json!(15)),
            ("session_end", "echo, and 1 more word", false, &json!(15)),
        ]
    );
    assert_eq!(v["hooks"][2]["modes"], json!(["interactive", "relay"]));
    let settings: Vec<(&str, bool)> = v["settings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["key"].as_str().unwrap(), s["why"].is_string()))
        .collect();
    // The page's own (`theme`) is left out; what does not hold says why.
    assert_eq!(
        settings,
        [
            ("model", false),
            ("reasoning_effort", true),
            ("request_extra.headers", false),
            ("model_options.one", false),
            ("model_options.two", true),
        ]
    );
    assert!(!v.to_string().contains("wren"), "{v:#}");
    let servers: Vec<(&str, bool)> = v["servers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["run"].as_str().unwrap(), s["on"].as_bool().unwrap()))
        .collect();
    assert_eq!(
        servers,
        [("beds-mcp, and 1 more word", true), ("", false), ("", true)]
    );
    let listed = v["servers"][2]["why"].as_str().unwrap();
    assert!(listed.contains("is a list"), "{listed}");
    assert_eq!(facts(&v, "model")[0]["value"], "one");
    assert_eq!(facts(&v, "effort")[0]["value"], "low");
    // What a reader says itself is never taken for a secret.
    for fact in v["facts"].as_array().unwrap() {
        let why = fact["why"].as_str().unwrap_or_default();
        assert!(!why.contains("not shown)"), "{fact:#}");
    }
    // Everything shown says how it is known.
    for list in ["instructions", "skills", "hooks", "settings", "servers"] {
        for item in v[list].as_array().unwrap() {
            assert!(item["basis"].is_string(), "{item:#}");
        }
    }

    // A file that does not read stops Freehand, and is said without its text.
    let file = w.home.join(".freehand/config.json");
    put(&file, "{\"api_base\": \"wren\"");
    let v = shape(&w, &w.dir, "freehand").await;
    let notes = v["notes"].to_string();
    assert!(notes.contains("starts no session"), "{notes}");
    assert!(!v.to_string().contains("wren"), "{v:#}");

    // Without one there is nothing to rest on but the program itself.
    std::fs::remove_file(&file).unwrap();
    let v = shape(&w, &w.dir, "freehand").await;
    assert_eq!(v["files"][0]["present"], false);
    assert_eq!(facts(&v, "model")[0]["basis"], "inferred");
    assert!(
        !v["facts"].to_string().contains(&p(&file)),
        "a chat is told only of files that are there: {v:#}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_home_folder_lists_a_skill_once_and_a_bare_repository_has_no_root() {
    let w = world(&[]);
    let v = shape(&w, &w.home, "freehand").await;
    let own = w.home.join(".freehand/skills");
    assert_eq!(
        stand(&v, "skills"),
        want(&[
            (own.join("tidy/SKILL.md"), "start"),
            (own.join("quiet/SKILL.md"), "later"),
            (own.join("both/SKILL.md"), "start"),
        ])
    );
    // The folder around a bare repository, where its worktrees are.
    let (around, bare) = (w.above.join("around"), w.above.join("around/.bare"));
    put(&bare.join("HEAD"), "ref: refs/heads/main\n");
    put(&bare.join("config"), "[core]\n\tbare = true\n");
    put(&around.join(".git"), "gitdir: ./.bare\n");
    let v = shape(&w, &around, "freehand").await;
    assert_eq!(v["root"], Value::Null);
    let tree = bare.join("worktrees/main");
    put(&tree.join("HEAD"), "ref: refs/heads/main\n");
    put(&tree.join("commondir"), "../..\n");
    let main = around.join("main");
    put(&main.join(".git"), &format!("gitdir: {}\n", p(&tree)));
    let v = shape(&w, &main, "freehand").await;
    assert_eq!(v["root"], p(&main));
    // One right in a `.git` folder, too.
    let git = w.above.join("inside/.git");
    for folder in ["objects", "refs", "../notes"] {
        std::fs::create_dir_all(git.join(folder)).unwrap();
    }
    put(&git.join("HEAD"), "ref: refs/heads/main\n");
    let notes = w.above.join("inside/notes");
    for (config, root) in [
        ("[core]\n\tBare = Yes # none\n", Value::Null),
        ("[core]\n\tbare\n", Value::Null),
        (
            "[core]\n\tbare = false\n[x]\n\tbare = true\n",
            json!(p(notes.parent().unwrap())),
        ),
    ] {
        put(&git.join("config"), config);
        let v = shape(&w, &notes, "freehand").await;
        assert_eq!(v["root"], root, "{config}");
    }
}
