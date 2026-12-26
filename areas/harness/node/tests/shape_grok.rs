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

async fn start(home: &Path) -> Node {
    let config = format!("[harness]\nhome = {:?}\npath = []\n", home);
    Node::start(&[sessions::LISTING, ahjo_harness::LISTING], &config)
        .await
        .unwrap()
}

async fn shape(node: &Node, dir: &Path) -> Value {
    node.call(
        "harness_show_shape",
        json!({"dir": dir.to_string_lossy(), "harness": "grok"}),
    )
    .await
    .unwrap()
}

fn trust_value(v: &Value) -> &str {
    find(v, "facts", "about", "trust")["value"]
        .as_str()
        .unwrap()
}

fn grant(home: &Path, entries: &[(&Path, bool)]) {
    let mut text = String::new();
    for (path, trusted) in entries {
        text.push_str(&format!(
            "[folders.{:?}]\ntrusted = {trusted}\n",
            path.to_string_lossy()
        ));
    }
    put(&home.join(".grok/trusted_folders.toml"), &text);
}

fn git(path: &Path) {
    std::fs::create_dir_all(path.join(".git")).unwrap();
    put(&path.join(".git/HEAD"), "ref: refs/heads/main\n");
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
    // Seen in a run, but no Grok is found here to be the same one.
    assert_eq!(project_rules["basis"], "inferred");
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
    // Which entry wins a name is settled before the untrusted
    // project's are dropped, so neither alpha starts (seen in a
    // request; `inspect` shows the user's on).
    assert!(
        alpha.iter().all(|s| s["on"] == false),
        "neither alpha starts: {alpha:#?}"
    );
    assert!(
        alpha
            .iter()
            .any(|s| s["origin"] == "user"
                && s["why"].as_str().unwrap().contains("neither starts")),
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
        models.iter().any(|s| s["value"] == "project-model"
            && s["overridden"] == false
            && s["why"].as_str().unwrap().contains("loads only")),
        "a project section that does not load says so, not overridden: {models:#?}"
    );
    // Every file read is listed, the trust store included once planted.
    let files: Vec<&str> = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    for planted in [
        w.home.join(".grok/config.toml"),
        w.home.join(".grok/hooks/mine.json"),
        w.project.join(".grok/config.toml"),
        w.project.join(".grok/hooks/guard.json"),
    ] {
        assert!(
            files.contains(&p(&planted).as_str()),
            "{planted:?} in {files:#?}"
        );
    }
    // A skill's description is its own, not a citation.
    assert_eq!(
        find(&v, "skills", "name", "userone")["description"],
        "The user's."
    );
    assert!(find(&v, "skills", "name", "userone")["why"].is_null());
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
        at(&w.dir.join("AGENTS.md")) < at(&w.home.join(".grok/AGENTS.md")),
        "the project's files before the user's, as a request carries them: {paths:#?}"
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

/// The seven rows of the trust-key table: one key is looked up, never
/// the nearest grant above the folder.
#[tokio::test(flavor = "multi_thread")]
async fn trust_looks_up_one_key() {
    let home = fresh_dir("ahjo-harness-grok-trust-home");
    let srv = fresh_dir("ahjo-harness-grok-trust-srv");
    let plain = srv.join("plain");
    std::fs::create_dir_all(plain.join("sub")).unwrap();
    let repo = srv.join("repo");
    git(&repo);
    std::fs::create_dir_all(repo.join("sub/deep")).unwrap();
    // A worktree of the repo, and a link that leads to it.
    let worktree = srv.join("worktree");
    std::fs::create_dir_all(repo.join(".git/worktrees/worktree")).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    put(
        &worktree.join(".git"),
        &format!(
            "gitdir: {}\n",
            repo.join(".git/worktrees/worktree").display()
        ),
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink(&repo, srv.join("link")).unwrap();
    let node = start(&home).await;

    grant(&home, &[(&plain, true)]);
    assert_eq!(
        trust_value(&shape(&node, &plain.join("sub")).await),
        "not trusted"
    );
    grant(&home, &[(&srv, true)]);
    assert_eq!(trust_value(&shape(&node, &plain).await), "not trusted");
    grant(&home, &[(Path::new("/"), true)]);
    assert_eq!(trust_value(&shape(&node, &plain).await), "not trusted");
    grant(&home, &[(&repo.join("sub"), true)]);
    assert_eq!(
        trust_value(&shape(&node, &repo.join("sub/deep")).await),
        "not trusted"
    );
    grant(&home, &[(&repo, false), (&repo.join("sub"), true)]);
    assert_eq!(
        trust_value(&shape(&node, &repo.join("sub")).await),
        "not trusted"
    );
    grant(&home, &[(&repo, true), (&repo.join("sub"), false)]);
    assert_eq!(
        trust_value(&shape(&node, &repo.join("sub/deep")).await),
        "trusted"
    );
    grant(&home, &[(&repo, true)]);
    assert_eq!(trust_value(&shape(&node, &worktree).await), "trusted");
    #[cfg(unix)]
    assert_eq!(
        trust_value(&shape(&node, &srv.join("link")).await),
        "trusted"
    );

    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// Home as a repository reads only the launch folder's project files,
/// and starting in home lists each of the user's things once.
#[tokio::test(flavor = "multi_thread")]
async fn home_repository_reads_the_launch_folder_alone() {
    let home = fresh_dir("ahjo-harness-grok-home-repo");
    git(&home);
    put(&home.join("AGENTS.md"), "Home rules.\n");
    put(&home.join("work/AGENTS.md"), "Work rules.\n");
    put(&home.join("work/inhome/AGENTS.md"), "Launch rules.\n");
    put(&home.join(".grok/AGENTS.md"), "Mine.\n");
    put(
        &home.join(".grok/hooks/mine.json"),
        &json!({"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "mine"}]}]}})
            .to_string(),
    );
    put(
        &home.join(".claude/settings.json"),
        &json!({"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "claude-mine"}]}]}})
            .to_string(),
    );
    put(
        &home.join(".grok/skills/one/SKILL.md"),
        "---\nname: one\ndescription: One.\n---\n",
    );
    put(
        &home.join(".cursor/skills/shell/SKILL.md"),
        "---\nname: shell\ndescription: Shell.\n---\n",
    );
    put(
        &home.join(".grok/config.toml"),
        "[models]\ndefault = \"grok-4\"\n",
    );
    let node = start(&home).await;
    let launch = home.join("work/inhome");

    grant(&home, &[(&launch, true)]);
    let v = shape(&node, &launch).await;
    assert_eq!(trust_value(&v), "trusted");
    assert_eq!(instruction(&v, &launch.join("AGENTS.md"))["load"], "start");
    for absent in [home.join("AGENTS.md"), home.join("work/AGENTS.md")] {
        assert!(
            !v["instructions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["path"] == absent.to_string_lossy().as_ref()),
            "{absent:?} is not read: {:#}",
            v["instructions"]
        );
    }
    grant(&home, &[(&home, true)]);
    assert_eq!(trust_value(&shape(&node, &launch).await), "not trusted");

    let v = shape(&node, &home).await;
    for run in ["mine", "claude-mine"] {
        assert_eq!(
            v["hooks"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|h| h["run"] == run)
                .count(),
            1,
            "{run} once: {:#}",
            v["hooks"]
        );
    }
    let ones: Vec<_> = v["skills"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["name"] == "one")
        .collect();
    assert_eq!(ones.len(), 1);
    assert_eq!(ones[0]["origin"], "user", "home skills are the user's");
    assert!(
        !v["skills"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "shell"),
        "Cursor's shell skill is never listed: {:#}",
        v["skills"]
    );
    assert_eq!(
        v["files"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["path"] == home.join(".grok/config.toml").to_string_lossy().as_ref())
            .count(),
        1
    );

    node.stop().await;
    std::fs::remove_dir_all(&home).unwrap();
}

/// A requirements file never ungates folder trust, a trust file that
/// cannot be read is noted, and every file read is listed.
#[tokio::test(flavor = "multi_thread")]
async fn requirements_never_ungate_and_unread_files_are_noted() {
    let w = world();
    put(
        &w.home.join(".grok/requirements.toml"),
        "[folder_trust]\nenabled = false\n",
    );
    put(&w.home.join(".grok/trusted_folders.toml"), "not [ toml");
    let node = start(&w.home).await;
    let v = shape(&node, &w.dir).await;
    assert_eq!(trust_value(&v), "not trusted");
    let notes = v["notes"].to_string();
    assert!(
        notes.contains("trusted_folders.toml") && notes.contains("does not read as"),
        "{notes}"
    );
    let files: Vec<&str> = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    for planted in [
        w.home.join(".grok/requirements.toml"),
        w.home.join(".grok/trusted_folders.toml"),
        w.project.join(".grok/config.toml"),
    ] {
        assert!(
            files.contains(&planted.to_string_lossy().as_ref()),
            "{planted:?} in {files:#?}"
        );
    }
    node.stop().await;
    for d in [&w.home, &w.srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// Reading order — the project's files before the user's, as a
/// request carries them, each group in its own order — one file
/// under two names, and `.gitignore` in both directions.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn order_dedup_and_gitignore() {
    let home = fresh_dir("ahjo-harness-grok-order-home");
    let srv = fresh_dir("ahjo-harness-grok-order-srv");
    let repo = srv.join("repo");
    git(&repo);
    put(&home.join(".grok/AGENTS.md"), "Mine.\n");
    put(&home.join(".claude/CLAUDE.md"), "Claude mine.\n");
    put(&repo.join(".cursorrules"), "Cursor first.\n");
    put(&repo.join("AGENTS.md"), "Shared rules.\n");
    std::os::unix::fs::symlink(repo.join("AGENTS.md"), repo.join("CLAUDE.md")).unwrap();
    put(&repo.join("sub/AGENTS.md"), "Deeper rules.\n");
    put(&repo.join("gen/AGENTS.md"), "Generated rules.\n");
    put(
        &repo.join(".cursor/rules/y.mdc"),
        "---\nalwaysApply: true\n---\nY.\n",
    );
    put(&repo.join(".cursor/rules/z.md"), "Z.\n");
    put(&repo.join(".gitignore"), "gen/\n/AGENTS.md\n");
    grant(&home, &[(&repo, true)]);
    let node = start(&home).await;
    let v = shape(&node, &repo).await;
    let paths: Vec<&str> = v["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["path"].as_str().unwrap())
        .collect();
    let at = |path: &Path| {
        paths
            .iter()
            .position(|x| *x == path.to_string_lossy().as_ref())
            .unwrap_or_else(|| panic!("{path:?} in {paths:#?}"))
    };
    assert!(at(&repo.join(".cursorrules")) < at(&repo.join("CLAUDE.md")));
    assert!(
        at(&repo.join(".cursor/rules/y.mdc")) < at(&repo.join(".cursor/rules/z.md")),
        "md and mdc sort together: {paths:#?}"
    );
    // The project's group whole before the user's, though `inspect`
    // lists the user's first; within the user's, `$GROK_HOME` before
    // `~/.claude`. Folders below stay last: they are read when the
    // agent works there, not at start.
    assert!(
        at(&repo.join(".cursor/rules/z.md")) < at(&home.join(".grok/AGENTS.md")),
        "the project's files before the user's: {paths:#?}"
    );
    assert!(
        at(&home.join(".grok/AGENTS.md")) < at(&home.join(".claude/CLAUDE.md")),
        "the user's own order kept: {paths:#?}"
    );
    assert!(
        at(&home.join(".claude/CLAUDE.md")) < at(&repo.join("sub/AGENTS.md")),
        "folders below last: {paths:#?}"
    );
    // The linked pair is one file, under the first name checked, and
    // the anchored ignore line leaves the deeper one loading.
    assert_eq!(
        paths
            .iter()
            .filter(|x| **x == repo.join("AGENTS.md").to_string_lossy().as_ref()
                || **x == repo.join("CLAUDE.md").to_string_lossy().as_ref())
            .count(),
        1
    );
    assert_eq!(
        instruction(&v, &repo.join("sub/AGENTS.md"))["load"],
        "later"
    );
    // The deeper file is not left out by the anchored line.
    let v = shape(&node, &repo.join("sub")).await;
    assert_eq!(
        instruction(&v, &repo.join("sub/AGENTS.md"))["load"],
        "start"
    );
    // Start in the generated folder: the
    // folder pattern leaves it out, naming the ignore file.
    let v = shape(&node, &repo.join("gen")).await;
    let generated = instruction(&v, &repo.join("gen/AGENTS.md"));
    assert_eq!(generated["load"], "off");
    assert!(
        generated["why"]
            .as_str()
            .unwrap()
            .contains(repo.join(".gitignore").to_string_lossy().as_ref()),
        "{generated}"
    );
    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// Which server wins, which list wins, Cursor's commented `mcp.json`,
/// and Claude's permission rules.
#[tokio::test(flavor = "multi_thread")]
async fn server_and_setting_winners() {
    let home = fresh_dir("ahjo-harness-grok-win-home");
    let srv = fresh_dir("ahjo-harness-grok-win-srv");
    let repo = srv.join("repo");
    git(&repo);
    put(
        &home.join(".grok/managed_config.toml"),
        "[skills]\ndisabled = [\"b\"]\n\n[compat.claude]\nhooks = false\n",
    );
    put(
        &home.join(".grok/config.toml"),
        "[skills]\ndisabled = [\"a\"]\n\n[compat.claude]\nskills = false\n\n\
         [mcp_servers.alpha]\ncommand = \"user-alpha\"\n\n\
         [mcp_servers.beta]\ncommand = \"user-beta\"\n\n\
         [mcp_servers.gamma]\ncommand = \"user-gamma\"\n",
    );
    put(
        &home.join(".grok/requirements.toml"),
        "[mcp_servers.alpha]\ncommand = \"req-alpha\"\n\n\
         [mcp_servers.beta]\ncommand = \"req-beta\"\nenabled = false\n",
    );
    put(
        &repo.join(".grok/config.toml"),
        "[mcp_servers.gamma]\ncommand = \"proj-gamma\"\nenabled = false\n",
    );
    put(
        &repo.join(".cursor/mcp.json"),
        "// a comment\n{\"mcpServers\": {\"epsilon\": {\"command\": \"eps\",},},}\n",
    );
    put(
        &home.join(".claude/skills/one/SKILL.md"),
        "---\nname: one\ndescription: One.\n---\n",
    );
    put(
        &home.join(".claude/settings.json"),
        &json!({"permissions": {"deny": ["WebFetch"]}}).to_string(),
    );
    put(
        &repo.join(".claude/settings.json"),
        &json!({"permissions": {"allow": ["Bash(ls)"]}}).to_string(),
    );
    grant(&home, &[(&repo, true)]);
    let node = start(&home).await;
    let v = shape(&node, &repo).await;
    let server = |name: &str, run: &str| {
        v["servers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == name && s["run"] == run)
            .unwrap_or_else(|| panic!("no server {name}/{run}: {:#}", v["servers"]))
            .clone()
    };
    assert_eq!(server("alpha", "req-alpha")["on"], true);
    assert_eq!(server("alpha", "user-alpha")["on"], false);
    assert!(
        server("alpha", "user-alpha")["why"]
            .as_str()
            .unwrap()
            .contains("requirements.toml"),
        "the winner's file is named"
    );
    assert_eq!(server("beta", "user-beta")["on"], false);
    assert_eq!(server("gamma", "user-gamma")["on"], false);
    assert_eq!(server("epsilon", "eps")["on"], true);
    let setting = |key: &str, value: Value| {
        v["settings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["key"] == key && s["value"] == value)
            .unwrap_or_else(|| panic!("no setting {key}={value}: {:#}", v["settings"]))
            .clone()
    };
    assert_eq!(setting("skills.disabled", json!(["b"]))["overridden"], true);
    assert_eq!(
        setting("skills.disabled", json!(["a"]))["overridden"],
        false
    );
    assert_eq!(
        setting("compat.claude.hooks", json!(false))["overridden"],
        false
    );
    assert_eq!(
        setting("compat.claude.skills", json!(false))["overridden"],
        false
    );
    assert_eq!(
        setting("permissions.deny", json!(["WebFetch"]))["origin"],
        "user"
    );
    assert_eq!(
        setting("permissions.allow", json!(["Bash(ls)"]))["origin"],
        "project"
    );
    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// Hooks that never run, hooks from `hooks-paths`, and skill names and
/// descriptions as Grok has them.
#[tokio::test(flavor = "multi_thread")]
async fn hooks_and_skills_as_grok_has_them() {
    let home = fresh_dir("ahjo-harness-grok-hooks-home");
    let srv = fresh_dir("ahjo-harness-grok-hooks-srv");
    let repo = srv.join("repo");
    git(&repo);
    put(
        &home.join(".grok/hooks/mine.json"),
        &json!({"hooks": {
            "SessionStart": [{"hooks": [{"type": "command", "command": "mine"}]}],
            "NoSuchEvent": [{"hooks": [{"type": "command", "command": "never"}]}]
        }})
        .to_string(),
    );
    put(&home.join(".grok/hooks/blank.json"), "");
    put(
        &home.join(".grok/requirements.toml"),
        "[[hooks.SessionStart]]\n[[hooks.SessionStart.hooks]]\ntype = \"command\"\ncommand = \"req-hook\"\n",
    );
    let extra = srv.join("extra-hooks");
    put(
        &extra.join("x.json"),
        &json!({"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "extra"}]}]}})
            .to_string(),
    );
    put(
        &home.join(".grok/hooks-paths"),
        &format!("{}\n", extra.display()),
    );
    let flat = json!({"hooks": {"SessionStart": [{"command": "flat"}]}}).to_string();
    put(&home.join(".cursor/hooks.json"), &flat);
    put(
        &repo.join("sub/.cursor/hooks.json"),
        &flat.replace("flat", "sub-flat"),
    );
    put(
        &home.join(".grok/skills/My Skill_two/SKILL.md"),
        "---\nname: My Skill_two\n---\nDoes a thing.\n\nMore.\n",
    );
    put(
        &home.join(".cursor/skills/shell/SKILL.md"),
        "---\nname: shell\ndescription: Cursor's shell.\n---\n",
    );
    put(
        &home.join(".grok/skills/shy/SKILL.md"),
        "---\nname: shy\ndescription: d\ndisable-model-invocation: true # mine\n---\n",
    );
    for (name, more) in [
        ("rusty", ""),
        ("shy-rusty", "disable-model-invocation: True\n"),
    ] {
        let text = format!("---\nname: {name}\ndescription: d\npaths: \"*.rs\"\n{more}---\n");
        put(
            &home.join(".grok/skills").join(name).join("SKILL.md"),
            &text,
        );
    }
    // Names outside ASCII: a letter becomes a hyphen. A name with
    // nothing left takes its folder's name, and when the folder has
    // no ASCII letter or digit either, `inspect` does not list the
    // skill but a real request carries it; the same for a command
    // file.
    put(
        &home.join(".grok/skills/päivä/SKILL.md"),
        "---\nname: päivä\ndescription: A day.\n---\n",
    );
    put(
        &home.join(".grok/skills/日本語/SKILL.md"),
        "---\nname: 日本語\ndescription: Japanese.\n---\n",
    );
    put(
        &home.join(".grok/skills/韓国語/SKILL.md"),
        "---\nname: 한국어\ndescription: Korean.\n---\n",
    );
    put(
        &home.join(".grok/commands/日本.md"),
        "---\ndescription: A command.\n---\n",
    );
    put(
        &home.join(".claude/settings.json"),
        &json!({"enabledPlugins": {"mine@market": true}}).to_string(),
    );
    grant(&home, &[(&repo, true)]);
    let node = start(&home).await;
    let v = shape(&node, &repo.join("sub")).await;
    assert_eq!(find(&v, "hooks", "run", "never")["on"], false);
    assert_eq!(find(&v, "hooks", "run", "extra")["on"], true);
    assert_eq!(find(&v, "hooks", "run", "flat")["on"], false);
    assert_eq!(find(&v, "hooks", "run", "sub-flat")["on"], false);
    let req = find(&v, "hooks", "run", "req-hook");
    assert_eq!(req["on"], true);
    assert_eq!(req["origin"], "user");
    assert!(req["note"].as_str().unwrap().contains("signature"));
    assert!(
        !v["notes"].to_string().contains("blank.json"),
        "a blank hook file is no error: {:#}",
        v["notes"]
    );
    assert!(
        v["notes"].to_string().contains("Plugins may be on"),
        "{:#}",
        v["notes"]
    );
    let skill = find(&v, "skills", "name", "my-skill-two");
    assert_eq!(skill["description"], "Does a thing.");
    for name in ["shy", "shy-rusty"] {
        let shy = find(&v, "skills", "name", name);
        assert_eq!(
            (&shy["load"], &shy["why"]),
            (&json!("later"), &json!("only when asked for by name")),
            "{name}"
        );
    }
    let rusty = find(&v, "skills", "name", "rusty");
    assert_eq!(rusty["load"], "later");
    assert!(
        rusty["why"].as_str().unwrap().contains("its paths"),
        "{rusty}"
    );
    assert_eq!(find(&v, "skills", "name", "p-iv")["load"], "start");
    for name in ["日本語", "韓国語", "日本"] {
        let skill = find(&v, "skills", "name", name);
        assert_eq!(skill["load"], "start", "{name}: {skill}");
    }
    assert!(
        !v["skills"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "shell"),
        "Cursor's shell skill is never listed"
    );

    // Untrusted, the requirements hook waits as the user's own.
    grant(&home, &[]);
    let v = shape(&node, &repo).await;
    let req = find(&v, "hooks", "run", "req-hook");
    assert_eq!(req["on"], false);
    assert_eq!(req["modes"], json!(["interactive"]));

    // The managed-only pin, engaged by a value that is not a boolean,
    // skips the user's hooks and names its file.
    put(
        &home.join(".grok/managed_config.toml"),
        "allow_managed_hooks_only = \"yes\"\n",
    );
    grant(&home, &[(&repo, true)]);
    let v = shape(&node, &repo).await;
    let mine = find(&v, "hooks", "run", "mine");
    assert_eq!(mine["on"], false);
    assert!(
        mine["why"].is_null()
            && mine["note"]
                .as_str()
                .unwrap()
                .contains("managed_config.toml"),
        "{mine}"
    );
    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// A folder where only the user's own files apply.
#[tokio::test(flavor = "multi_thread")]
async fn only_the_users_files_apply() {
    let home = fresh_dir("ahjo-harness-grok-user-home");
    let srv = fresh_dir("ahjo-harness-grok-user-srv");
    let plain = srv.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    put(&home.join(".grok/AGENTS.md"), "Mine.\n");
    put(
        &home.join(".grok/skills/one/SKILL.md"),
        "---\nname: one\ndescription: One.\n---\n",
    );
    put(
        &home.join(".grok/config.toml"),
        "[mcp_servers.alpha]\ncommand = \"alpha-mcp\"\n",
    );
    grant(&home, &[(&plain, true)]);
    let node = start(&home).await;
    let v = shape(&node, &plain).await;
    assert_eq!(trust_value(&v), "trusted");
    for list in ["instructions", "skills", "hooks", "servers"] {
        for item in v[list].as_array().unwrap() {
            assert_ne!(item["origin"], "project", "{list}: {item}");
        }
    }
    assert_eq!(find(&v, "skills", "name", "one")["load"], "start");
    assert_eq!(find(&v, "servers", "name", "alpha")["on"], true);
    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// The Claude import marker, Claude's local files, Cursor's event
/// names and a `hooks-paths` file: what the second review found
/// (ahjo-qvrz.2, M1-M3).
#[tokio::test(flavor = "multi_thread")]
async fn claude_import_marker_and_event_names() {
    let home = fresh_dir("ahjo-harness-grok-import-home");
    let srv = fresh_dir("ahjo-harness-grok-import-srv");
    let project = srv.join("proj");
    git(&project);
    put(
        &home.join(".grok/config.toml"),
        "[claude_compat]\nimported = true\n",
    );
    let canon = |path: &Path| {
        std::fs::canonicalize(path)
            .unwrap()
            .to_string_lossy()
            .into_owned()
    };
    put(
        &home.join(".claude.json"),
        &json!({
            "mcpServers": {"userclaude": {"command": "user-claude"}},
            "projects": {
                canon(&project): {"mcpServers": {"localclaude": {"command": "local-claude"}}},
                canon(&srv): {"mcpServers": {"parentclaude": {"command": "parent-claude"}}}
            }
        })
        .to_string(),
    );
    put(
        &project.join(".mcp.json"),
        &json!({"mcpServers": {"projclaude": {"command": "proj-claude"}}}).to_string(),
    );
    let hook = |event: &str, run: &str| json!({"hooks": {event: [{"hooks": [{"type": "command", "command": run}]}]}});
    put(
        &home.join(".claude/settings.json"),
        &json!({
            "hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "user-claude-hook"}]}]},
            "permissions": {
                "allow": ["Bash(user-allow)"],
                "deny": ["Bash(user-deny)"],
                "ask": ["Bash(user-ask)"],
                "defaultMode": "acceptEdits"
            }
        })
        .to_string(),
    );
    put(
        &home.join(".claude/settings.local.json"),
        &json!({
            "hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "user-local-claude-hook"}]}]},
            "permissions": {
                "allow": ["Bash(user-local-allow)"],
                "deny": ["Bash(user-local-deny)"],
                "ask": ["Bash(user-local-ask)"],
                "defaultMode": "dontAsk"
            }
        })
        .to_string(),
    );
    put(
        &project.join(".claude/settings.json"),
        &json!({
            "hooks": {"PreToolUse": [{"hooks": [{"type": "command", "command": "proj-claude-hook"}]}]},
            "permissions": {"allow": ["Bash(proj-allow)"], "deny": ["Bash(proj-deny)"]}
        })
        .to_string(),
    );
    put(
        &project.join(".claude/settings.local.json"),
        &json!({
            "hooks": {"PreToolUse": [{"hooks": [{"type": "command", "command": "proj-local-claude-hook"}]}]},
            "permissions": {
                "allow": ["Bash(proj-local-allow)"],
                "deny": ["Bash(proj-local-deny)"],
                "ask": ["Bash(proj-local-ask)"],
                "defaultMode": "bypassPermissions"
            }
        })
        .to_string(),
    );
    // Cursor's names: a flat entry and a matcher group.
    put(
        &home.join(".cursor/hooks.json"),
        &json!({"hooks": {
            "stop": [{"command": "cursor-stop"}],
            "preToolUse": [{"hooks": [{"type": "command", "command": "cursor-pre"}]}]
        }})
        .to_string(),
    );
    put(
        &home.join(".grok/hooks/names.json"),
        &json!({"hooks": {
            "SubagentEnd": [{"hooks": [{"type": "command", "command": "sub-end"}]}],
            "pre_tool_use": [{"hooks": [{"type": "command", "command": "snake-pre"}]}],
            "beforeShellExecution": [{"hooks": [{"type": "command", "command": "before-shell"}]}],
            "afterAgentResponse": [{"hooks": [{"type": "command", "command": "after-response"}]}],
            "afterAgentThought": [{"hooks": [{"type": "command", "command": "after-thought"}]}],
            "PRETOOLUSE": [{"hooks": [{"type": "command", "command": "loud"}]}],
            "pre-tool-use": [{"hooks": [{"type": "command", "command": "dashed"}]}],
            "before_shell_execution": [{"hooks": [{"type": "command", "command": "snake-shell"}]}],
            "NoSuch": [{"hooks": [{"type": "command", "command": "no-such"}]}],
            "PermissionRequest": [{"hooks": [{"type": "command", "command": "perm-req"}]}]
        }})
        .to_string(),
    );
    put(
        &srv.join("elsewhere/my-hooks.json"),
        &hook("SessionEnd", "named-file").to_string(),
    );
    put(
        &home.join(".grok/hooks-paths"),
        &format!("{}\n", srv.join("elsewhere/my-hooks.json").display()),
    );
    grant(&home, &[(&project, true)]);
    let node = start(&home).await;
    let v = shape(&node, &project).await;
    assert_eq!(trust_value(&v), "trusted");

    // Imported: Claude's servers are off, naming the config that sets
    // the marker, and the launch folder's entry is the only project
    // entry read.
    for name in ["userclaude", "localclaude", "projclaude"] {
        let server = find(&v, "servers", "name", name);
        assert_eq!(server["on"], false, "{name}: {server}");
        assert!(
            server["why"]
                .as_str()
                .unwrap()
                .contains(home.join(".grok/config.toml").to_string_lossy().as_ref()),
            "{name} names the marker's file: {server}"
        );
    }
    assert_eq!(
        find(&v, "servers", "name", "localclaude")["origin"],
        "local"
    );
    assert!(
        !v["servers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "parentclaude"),
        "a parent folder's entry is not read: {:#}",
        v["servers"]
    );
    for run in [
        "user-claude-hook",
        "proj-claude-hook",
        "user-local-claude-hook",
        "proj-local-claude-hook",
    ] {
        let h = find(&v, "hooks", "run", run);
        assert_eq!(h["on"], false, "{run}: {h}");
        assert!(
            h["note"]
                .as_str()
                .unwrap()
                .contains("claude_compat.imported"),
            "{run}: {h}"
        );
    }
    // `allow` and `defaultMode` are dropped from both file names,
    // `settings.local.json` included; `deny` and `ask` stand.
    let setting = |value: &str| {
        v["settings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["value"].to_string().contains(value))
            .unwrap_or_else(|| panic!("no setting with {value}: {:#}", v["settings"]))
            .clone()
    };
    for dropped in [
        "user-allow",
        "proj-allow",
        "acceptEdits",
        "user-local-allow",
        "proj-local-allow",
        "dontAsk",
        "bypassPermissions",
    ] {
        assert!(
            setting(dropped)["why"]
                .as_str()
                .unwrap()
                .contains("claude_compat.imported"),
            "{dropped}: {}",
            setting(dropped)
        );
    }
    for kept in [
        "user-deny",
        "user-ask",
        "proj-deny",
        "user-local-deny",
        "user-local-ask",
        "proj-local-deny",
        "proj-local-ask",
    ] {
        assert!(setting(kept)["why"].is_null(), "{kept}: {}", setting(kept));
    }

    // Event names as Grok reads them, the written name kept in place.
    let stop = find(&v, "hooks", "run", "cursor-stop");
    assert_eq!(stop["event"], "Stop");
    assert_eq!(stop["at"]["event"], "stop");
    assert!(
        !stop["note"]
            .as_str()
            .unwrap_or_default()
            .contains("does not know"),
        "{stop}"
    );
    for (run, event, written) in [
        ("cursor-pre", "PreToolUse", "preToolUse"),
        ("sub-end", "SubagentStop", "SubagentEnd"),
        ("snake-pre", "PreToolUse", "pre_tool_use"),
        ("before-shell", "PreToolUse", "beforeShellExecution"),
        ("after-response", "Stop", "afterAgentResponse"),
        ("after-thought", "PostToolUse", "afterAgentThought"),
        ("named-file", "SessionEnd", "SessionEnd"),
    ] {
        let h = find(&v, "hooks", "run", run);
        assert_eq!(h["event"], event, "{run}: {h}");
        assert_eq!(h["at"]["event"], written, "{run}: {h}");
        assert_eq!(h["on"], true, "{run}: {h}");
    }
    for run in ["no-such", "perm-req", "loud", "dashed", "snake-shell"] {
        let h = find(&v, "hooks", "run", run);
        assert_eq!(h["on"], false, "{run}: {h}");
        assert!(
            h["note"].as_str().unwrap().contains("does not know"),
            "{run}: {h}"
        );
    }
    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// Grok 2.0.25 reads the import marker in the user's own file alone.
#[tokio::test(flavor = "multi_thread")]
async fn what_grok_leaves_unsaid_is_told_or_noted() {
    let home = fresh_dir("ahjo-harness-grok-rest-home");
    let srv = fresh_dir("ahjo-harness-grok-rest-srv");
    let project = srv.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let servers = json!({"mcpServers": {"c": {"command": "c"}}});
    put(&home.join(".claude.json"), &servers.to_string());
    let marker = "[claude_compat]\nimported = true\n";
    put(&home.join(".grok/managed_config.toml"), marker);
    put(&home.join(".grok/requirements.toml"), marker);
    for (name, paths) in [("none", "paths:\n"), ("some", "paths: \"*.rs\"\n")] {
        let text = format!("---\nname: {name}\ndescription: d\n{paths}---\n");
        put(
            &home.join(".grok/skills").join(name).join("SKILL.md"),
            &text,
        );
    }
    // A worktree, whose main checkout has the rules Grok also follows.
    let main = srv.join("main");
    let own = main.join(".git/worktrees/proj");
    put(&own.join("HEAD"), "ref: refs/heads/x\n");
    put(
        &project.join(".git"),
        &format!("gitdir: {}\n", own.display()),
    );
    let rules = main.join(".claude/settings.local.json");
    put(&rules, r#"{"permissions": {"deny": ["Bash(x)"]}}"#);
    let node = start(&home).await;
    let v = shape(&node, &project).await;
    assert_eq!(find(&v, "servers", "name", "c")["on"], true);
    assert_eq!(find(&v, "skills", "name", "none")["load"], "start");
    assert_eq!(find(&v, "skills", "name", "some")["load"], "later");
    let notes = v["notes"].to_string();
    assert!(notes.contains(&*rules.to_string_lossy()), "{notes}");
    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// A user's skill linked to the project's own loads while the project
/// is untrusted, and a `CLAUDE.md` linked to `AGENTS.md` and left out
/// by `.gitignore` does not keep `AGENTS.md` out (M6).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn linked_skill_and_instruction_load() {
    let home = fresh_dir("ahjo-harness-grok-linked-home");
    let srv = fresh_dir("ahjo-harness-grok-linked-srv");
    let project = srv.join("proj");
    git(&project);
    put(
        &project.join(".agents/skills/foo/SKILL.md"),
        "---\nname: foo\ndescription: Foo.\n---\n",
    );
    std::fs::create_dir_all(home.join(".agents/skills")).unwrap();
    std::os::unix::fs::symlink(
        project.join(".agents/skills/foo"),
        home.join(".agents/skills/foo"),
    )
    .unwrap();
    put(&project.join("AGENTS.md"), "Rules.\n");
    std::os::unix::fs::symlink(project.join("AGENTS.md"), project.join("CLAUDE.md")).unwrap();
    put(&project.join(".gitignore"), "CLAUDE.md\n");
    let node = start(&home).await;
    let v = shape(&node, &project).await;
    assert_eq!(trust_value(&v), "not trusted");
    let foo: Vec<&Value> = v["skills"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["name"] == "foo")
        .collect();
    assert_eq!(foo.len(), 1, "{foo:#?}");
    assert_eq!(foo[0]["origin"], "user");
    assert_eq!(foo[0]["load"], "start");

    grant(&home, &[(&project, true)]);
    let v = shape(&node, &project).await;
    assert_eq!(instruction(&v, &project.join("AGENTS.md"))["load"], "start");
    assert!(
        !v["instructions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["path"] == project.join("CLAUDE.md").to_string_lossy().as_ref()),
        "the loading name is the one shown: {:#}",
        v["instructions"]
    );
    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// The user's `AGENTS.md` linked to the project's is one file,
/// counted as the project's while the project is trusted and as the
/// user's, in the user's place, while it waits for trust.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn users_agents_linked_to_the_projects() {
    let home = fresh_dir("ahjo-harness-grok-linked-agents-home");
    let srv = fresh_dir("ahjo-harness-grok-linked-agents-srv");
    let project = srv.join("proj");
    git(&project);
    put(&project.join("CLAUDE.md"), "Project Claude rules.\n");
    put(&project.join("AGENTS.md"), "Shared rules.\n");
    std::fs::create_dir_all(home.join(".grok/rules")).unwrap();
    std::os::unix::fs::symlink(project.join("AGENTS.md"), home.join(".grok/AGENTS.md")).unwrap();
    put(&home.join(".grok/rules/a.md"), "A home rule.\n");
    let node = start(&home).await;
    let agents = |v: &Value| {
        v["instructions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| {
                i["path"] == project.join("AGENTS.md").to_string_lossy().as_ref()
                    || i["path"] == home.join(".grok/AGENTS.md").to_string_lossy().as_ref()
            })
            .cloned()
            .collect::<Vec<_>>()
    };
    let at = |v: &Value, path: &Path| {
        v["instructions"]
            .as_array()
            .unwrap()
            .iter()
            .position(|i| i["path"] == path.to_string_lossy().as_ref())
            .unwrap_or_else(|| panic!("{path:?} in {:#}", v["instructions"]))
    };

    // Untrusted: the user's name, loading, in the user's place.
    let v = shape(&node, &project).await;
    assert_eq!(trust_value(&v), "not trusted");
    let shown = agents(&v);
    assert_eq!(shown.len(), 1, "{shown:#?}");
    assert_eq!(
        shown[0]["path"],
        home.join(".grok/AGENTS.md").to_string_lossy().as_ref()
    );
    assert_eq!(shown[0]["origin"], "user");
    assert_eq!(shown[0]["load"], "start");
    assert!(
        at(&v, &project.join("CLAUDE.md")) < at(&v, &home.join(".grok/AGENTS.md"))
            && at(&v, &home.join(".grok/AGENTS.md")) < at(&v, &home.join(".grok/rules/a.md")),
        "in the user's place: {:#}",
        v["instructions"]
    );

    // Trusted: the project's name, loading, in the project's place,
    // and the user's name not shown at all.
    grant(&home, &[(&project, true)]);
    let v = shape(&node, &project).await;
    assert_eq!(trust_value(&v), "trusted");
    let shown = agents(&v);
    assert_eq!(shown.len(), 1, "{shown:#?}");
    assert_eq!(
        shown[0]["path"],
        project.join("AGENTS.md").to_string_lossy().as_ref()
    );
    assert_eq!(shown[0]["origin"], "project");
    assert_eq!(shown[0]["load"], "start");
    assert!(
        at(&v, &project.join("AGENTS.md")) < at(&v, &home.join(".grok/rules/a.md")),
        "in the project's place, before the user's files: {:#}",
        v["instructions"]
    );
    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// Trust in a submodule is looked up by the submodule itself, not the
/// outer repository.
#[tokio::test(flavor = "multi_thread")]
async fn submodule_trust_is_its_own() {
    let home = fresh_dir("ahjo-harness-grok-sub-home");
    let srv = fresh_dir("ahjo-harness-grok-sub-srv");
    let outer = srv.join("outer");
    git(&outer);
    let sub = outer.join("sub");
    std::fs::create_dir_all(outer.join(".git/modules/sub")).unwrap();
    std::fs::create_dir_all(&sub).unwrap();
    put(
        &sub.join(".git"),
        &format!("gitdir: {}\n", outer.join(".git/modules/sub").display()),
    );
    put(&sub.join("AGENTS.md"), "Sub rules.\n");
    let node = start(&home).await;
    grant(&home, &[(&outer, true)]);
    let v = shape(&node, &sub).await;
    assert_eq!(
        trust_value(&v),
        "not trusted",
        "an outer grant does not cover a submodule"
    );
    grant(&home, &[(&sub, true)]);
    let v = shape(&node, &sub).await;
    assert_eq!(trust_value(&v), "trusted");
    assert_eq!(instruction(&v, &sub.join("AGENTS.md"))["load"], "start");
    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// What a real `grok -p` request showed and `grok inspect` did not
/// (ahjo-qvrz.2, review round 5): a project skill linked outside the
/// repository is not sent, one project hook source linked outside
/// stops every hook, and in an untrusted folder the server name is
/// settled before the project's entries are dropped. A skill with
/// `paths:` is not in the first request and an empty instruction
/// file is not sent.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn what_a_request_showed_and_inspect_did_not() {
    let home = fresh_dir("ahjo-harness-grok-request-home");
    let srv = fresh_dir("ahjo-harness-grok-request-srv");
    let hook = |run: &str| {
        json!({"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": run}]}]}})
            .to_string()
    };
    put(&home.join(".grok/hooks/mine.json"), &hook("mine"));
    put(
        &home.join(".grok/config.toml"),
        "[mcp_servers.alpha]\ncommand = \"user-alpha\"\n\n\
         [mcp_servers.gamma]\ncommand = \"user-gamma\"\n",
    );
    put(
        &home.join(".cursor/mcp.json"),
        &json!({"mcpServers": {"beta": {"command": "user-beta"}}}).to_string(),
    );
    let node = start(&home).await;
    let server = |v: &Value, run: &str| {
        v["servers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["run"] == run)
            .unwrap_or_else(|| panic!("no server {run}: {:#}", v["servers"]))
            .clone()
    };

    // Untrusted: the project's `.grok/config.toml` and
    // `.cursor/mcp.json` entries win their names first and are then
    // dropped, so neither of the pair starts. The project's
    // `.mcp.json` ranks below the user's files, so the user's starts.
    let repo = srv.join("servers");
    git(&repo);
    put(
        &repo.join(".grok/config.toml"),
        "[mcp_servers.alpha]\ncommand = \"proj-alpha\"\n",
    );
    put(
        &repo.join(".cursor/mcp.json"),
        &json!({"mcpServers": {"beta": {"command": "proj-beta"}}}).to_string(),
    );
    put(
        &repo.join(".mcp.json"),
        &json!({"mcpServers": {"gamma": {"command": "proj-gamma"}}}).to_string(),
    );
    let v = shape(&node, &repo).await;
    assert_eq!(trust_value(&v), "not trusted");
    for run in ["user-alpha", "proj-alpha", "user-beta", "proj-beta"] {
        assert_eq!(server(&v, run)["on"], false, "{run}: {}", server(&v, run));
    }
    assert!(
        server(&v, "user-alpha")["why"]
            .as_str()
            .unwrap()
            .contains("neither starts"),
        "{}",
        server(&v, "user-alpha")
    );
    assert_eq!(server(&v, "user-gamma")["on"], true);
    assert_eq!(server(&v, "proj-gamma")["on"], false);

    // A project skill linked outside the repository is not sent; one
    // linked inside it is. A `paths:` skill is not in the first
    // request, and an empty instruction file is not sent.
    let repo = srv.join("skills");
    git(&repo);
    put(
        &srv.join("outside-skill/SKILL.md"),
        "---\nname: out\ndescription: Out.\n---\n",
    );
    put(
        &repo.join("inside/skill/SKILL.md"),
        "---\nname: inside\ndescription: Inside.\n---\n",
    );
    std::fs::create_dir_all(repo.join(".grok/skills")).unwrap();
    std::os::unix::fs::symlink(srv.join("outside-skill"), repo.join(".grok/skills/out")).unwrap();
    std::os::unix::fs::symlink(repo.join("inside/skill"), repo.join(".grok/skills/inside"))
        .unwrap();
    put(
        &repo.join(".grok/skills/pathed/SKILL.md"),
        "---\nname: pathed\ndescription: Pathed.\npaths: [\"src/**\"]\n---\n",
    );
    put(
        &repo.join(".grok/skills/unpathed/SKILL.md"),
        "---\nname: unpathed\ndescription: Unpathed.\npaths: []\n---\n",
    );
    put(&repo.join("AGENTS.md"), "");
    put(&repo.join("CLAUDE.md"), " \n\n");
    grant(&home, &[(&repo, true)]);
    let v = shape(&node, &repo).await;
    let out = find(&v, "skills", "name", "out");
    assert_eq!(out["load"], "off", "{out}");
    assert!(
        out["why"].as_str().unwrap().contains("linked outside"),
        "{out}"
    );
    assert_eq!(find(&v, "skills", "name", "inside")["load"], "start");
    assert_eq!(find(&v, "skills", "name", "pathed")["load"], "later");
    assert_eq!(find(&v, "skills", "name", "unpathed")["load"], "start");
    for name in ["AGENTS.md", "CLAUDE.md"] {
        let empty = instruction(&v, &repo.join(name));
        assert_eq!(empty["load"], "off", "{empty}");
        assert!(empty["why"].as_str().unwrap().contains("empty"), "{empty}");
    }

    // One project hook source linked outside stops every hook, the
    // user's included, in each of its shapes.
    let poisoned = |v: &Value, what: &str| {
        for run in ["mine", "guard"] {
            let h = find(v, "hooks", "run", run);
            assert_eq!(h["on"], false, "{what}: {run}: {h}");
            assert!(
                h["note"].as_str().unwrap().contains("no hook at all"),
                "{what}: {run}: {h}"
            );
        }
        assert!(
            v["notes"].to_string().contains("Hooks loaded with 1 error"),
            "{what}: {:#}",
            v["notes"]
        );
    };
    let case = |name: &str| {
        let repo = srv.join(name);
        git(&repo);
        repo
    };
    // A `*.json` in `.grok/hooks` linked outside, with no hooks in it.
    let repo = case("poison-json");
    put(&repo.join(".grok/hooks/guard.json"), &hook("guard"));
    put(&srv.join("poison-json-out.json"), "{}");
    std::os::unix::fs::symlink(
        srv.join("poison-json-out.json"),
        repo.join(".grok/hooks/bad.json"),
    )
    .unwrap();
    grant(&home, &[(&repo, true)]);
    poisoned(&shape(&node, &repo).await, "hooks json linked out");
    // `.claude/settings.json` linked outside.
    let repo = case("poison-claude-settings");
    put(&repo.join(".grok/hooks/guard.json"), &hook("guard"));
    put(&srv.join("poison-settings.json"), "{}");
    std::fs::create_dir_all(repo.join(".claude")).unwrap();
    std::os::unix::fs::symlink(
        srv.join("poison-settings.json"),
        repo.join(".claude/settings.json"),
    )
    .unwrap();
    grant(&home, &[(&repo, true)]);
    poisoned(&shape(&node, &repo).await, "claude settings linked out");
    // `.cursor/hooks.json` a link that leads nowhere.
    let repo = case("poison-cursor-dangling");
    put(&repo.join(".grok/hooks/guard.json"), &hook("guard"));
    std::fs::create_dir_all(repo.join(".cursor")).unwrap();
    std::os::unix::fs::symlink(srv.join("nowhere.json"), repo.join(".cursor/hooks.json")).unwrap();
    grant(&home, &[(&repo, true)]);
    poisoned(&shape(&node, &repo).await, "cursor hooks dangling");
    // `.claude` itself a link outside, with no settings file in it.
    let repo = case("poison-claude-folder");
    put(&repo.join(".grok/hooks/guard.json"), &hook("guard"));
    std::fs::create_dir_all(srv.join("poison-claude-out")).unwrap();
    std::os::unix::fs::symlink(srv.join("poison-claude-out"), repo.join(".claude")).unwrap();
    grant(&home, &[(&repo, true)]);
    poisoned(&shape(&node, &repo).await, "claude folder linked out");
    // `.cursor` itself a link outside, with no hooks file in it.
    let repo = case("poison-cursor-folder");
    put(&repo.join(".grok/hooks/guard.json"), &hook("guard"));
    std::fs::create_dir_all(srv.join("poison-cursor-out")).unwrap();
    std::os::unix::fs::symlink(srv.join("poison-cursor-out"), repo.join(".cursor")).unwrap();
    grant(&home, &[(&repo, true)]);
    poisoned(&shape(&node, &repo).await, "cursor folder linked out");
    // `.grok/hooks` itself a link outside.
    let repo = case("poison-hooks-folder");
    put(&srv.join("poison-hooks-out/guard.json"), &hook("guard"));
    std::fs::create_dir_all(repo.join(".grok")).unwrap();
    std::os::unix::fs::symlink(srv.join("poison-hooks-out"), repo.join(".grok/hooks")).unwrap();
    grant(&home, &[(&repo, true)]);
    poisoned(&shape(&node, &repo).await, "hooks folder linked out");
    // `.grok` itself a link outside.
    let repo = case("poison-grok-folder");
    put(
        &srv.join("poison-grok-out/hooks/guard.json"),
        &hook("guard"),
    );
    std::os::unix::fs::symlink(srv.join("poison-grok-out"), repo.join(".grok")).unwrap();
    grant(&home, &[(&repo, true)]);
    poisoned(&shape(&node, &repo).await, "grok folder linked out");

    // What does not stop them: a linked file that is not JSON, a link
    // inside the repository, a linked file in `.grok/hooks` that is
    // no `.json`, and `.claude/skills` as a link.
    let repo = case("poison-none");
    put(&repo.join(".grok/hooks/guard.json"), &hook("guard"));
    put(&srv.join("not-json.json"), "not json");
    std::os::unix::fs::symlink(srv.join("not-json.json"), repo.join(".grok/hooks/bad.json"))
        .unwrap();
    put(&repo.join("linked-in.json"), &hook("linked-in"));
    std::os::unix::fs::symlink(
        repo.join("linked-in.json"),
        repo.join(".grok/hooks/in.json"),
    )
    .unwrap();
    put(&srv.join("notes.txt"), &hook("notes"));
    std::os::unix::fs::symlink(srv.join("notes.txt"), repo.join(".grok/hooks/notes.txt")).unwrap();
    std::fs::create_dir_all(srv.join("claude-skills-out")).unwrap();
    std::fs::create_dir_all(repo.join(".claude")).unwrap();
    std::os::unix::fs::symlink(srv.join("claude-skills-out"), repo.join(".claude/skills")).unwrap();
    grant(&home, &[(&repo, true)]);
    let v = shape(&node, &repo).await;
    for run in ["mine", "guard", "linked-in"] {
        assert_eq!(find(&v, "hooks", "run", run)["on"], true, "{run}");
    }
    assert!(
        !v["notes"].to_string().contains("no hook at all"),
        "{:#}",
        v["notes"]
    );

    // It holds in an untrusted folder and with the vendor's hooks
    // switched off in `[compat]`.
    put(
        &home.join(".grok/config.toml"),
        "[compat.claude]\nhooks = false\n",
    );
    let repo = case("poison-untrusted");
    put(&repo.join(".grok/hooks/guard.json"), &hook("guard"));
    put(&srv.join("poison-untrusted-settings.json"), "{}");
    std::fs::create_dir_all(repo.join(".claude")).unwrap();
    std::os::unix::fs::symlink(
        srv.join("poison-untrusted-settings.json"),
        repo.join(".claude/settings.local.json"),
    )
    .unwrap();
    grant(&home, &[]);
    let v = shape(&node, &repo).await;
    assert_eq!(trust_value(&v), "not trusted");
    poisoned(&v, "untrusted, compat off");
    // Its note does not also say that a headless run runs it.
    let mine = find(&v, "hooks", "run", "mine");
    assert!(!mine["note"].to_string().contains("headless"), "{mine}");

    node.stop().await;
    for d in [&home, &srv] {
        std::fs::remove_dir_all(d).unwrap();
    }
}
