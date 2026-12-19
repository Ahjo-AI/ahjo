//! Ahjo Brain through its own program, over a folder of Markdown: nothing
//! but `brain` and, for what is staged, Git.

mod corpus;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use corpus::{BAD, GOOD, POLICY};
use serde_json::Value;

/// How long a step may take on a busy machine.
const PATIENCE: Duration = Duration::from_secs(60);

/// What a command printed, its error output and its exit code.
type Ran = (String, String, i32);

/// A home of the test's own, with one brain's file in it.
struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    /// One whose brain is the folder `pages` in it.
    fn new() -> Home {
        let home = Home::of("");
        std::fs::create_dir(home.pages()).unwrap();
        let file = format!(
            "[server]\ndata = \"data\"\nlisten = \"127.0.0.1:0\"\n[brain]\npages = '{}'\n",
            home.pages().display()
        );
        std::fs::write(home.config().join("main.toml"), file).unwrap();
        home
    }

    fn of(text: &str) -> Home {
        let dir = tempfile::tempdir().unwrap();
        let home = Home { dir };
        std::fs::create_dir_all(home.config()).unwrap();
        std::fs::write(home.config().join("main.toml"), text).unwrap();
        home
    }

    fn config(&self) -> PathBuf {
        self.dir.path().join(".config/ahjo/brain")
    }

    fn pages(&self) -> PathBuf {
        self.dir.path().join("pages")
    }

    fn write(&self, path: &str, text: &str) {
        corpus::write(&self.pages(), &[(path, text)]);
    }

    fn remove(&self, path: &str) {
        std::fs::remove_file(self.pages().join(path)).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_brain"));
        command.args(args).current_dir(self.dir.path()).env_clear();
        for name in ["HOME", "XDG_CONFIG_HOME", "APPDATA"] {
            let at = match name {
                "HOME" => self.dir.path().to_owned(),
                _ => self.dir.path().join(".config"),
            };
            command.env(name, at);
        }
        // Git is found by it, and Windows opens no socket without the other.
        for name in ["PATH", "SystemRoot"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command
    }

    fn run(&self, args: &[&str]) -> Ran {
        ran(self.command(args))
    }

    /// What a command that must succeed printed.
    fn brain(&self, args: &[&str]) -> String {
        let (out, err, code) = self.run(args);
        assert_eq!((code, err.as_str()), (0, ""), "brain {args:?}: {out}");
        out
    }

    fn json(&self, args: &[&str]) -> Value {
        let (out, err, _) = self.run(&[args, &["--json"]].concat());
        serde_json::from_str(&out).unwrap_or_else(|_| panic!("{args:?}: {out}{err}"))
    }

    /// What `check` says, a line each, with its exit code.
    fn check(&self, args: &[&str]) -> (Vec<String>, i32) {
        let (out, err, code) = self.run(&[&["check"], args].concat());
        assert_eq!(err, "");
        (out.lines().map(str::to_owned).collect(), code)
    }

    fn serve(&self) -> Serving {
        let child = (self.command(&["serve"]))
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let serving = Serving(child);
        let started = Instant::now();
        while self.run(&["map"]).2 != 0 {
            assert!(started.elapsed() < PATIENCE, "the server never answered");
            std::thread::sleep(Duration::from_millis(10));
        }
        serving
    }

    fn git(&self, args: &[&str]) {
        let done = Command::new("git")
            .arg("-C")
            .arg(self.pages())
            .args([
                "-c",
                "user.name=Robin",
                "-c",
                "user.email=robin@example.invalid",
            ])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", self.dir.path().join("none"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&done.stderr).into_owned();
        assert!(done.status.success(), "git {args:?}: {said}");
    }
}

fn ran(mut command: Command) -> Ran {
    let done = command.output().unwrap();
    (
        String::from_utf8(done.stdout).unwrap(),
        String::from_utf8(done.stderr).unwrap(),
        done.status.code().unwrap(),
    )
}

/// A server process, killed outright when dropped.
struct Serving(Child);

impl Drop for Serving {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[track_caller]
fn holds(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(text.contains(part), "no {part:?} in:\n{text}");
    }
}

fn filled(pages: &[(&str, &str)]) -> (Home, Serving) {
    let home = Home::new();
    corpus::write(&home.pages(), pages);
    home.write("brain.toml", POLICY);
    let serving = home.serve();
    (home, serving)
}

#[test]
fn an_empty_folder_is_a_brain_and_its_first_page_is_read() {
    let home = Home::new();
    let (_, err, code) = home.run(&["map"]);
    assert_eq!(
        (err.as_str(), code),
        ("brain: Ahjo Brain \"main\" is not running\n", 1)
    );
    let _serving = home.serve();
    assert_eq!(home.check(&[]), (vec!["ok".into()], 0));
    holds(&home.brain(&["entity"]), &["No page declares an Entity."]);
    assert_eq!(
        home.run(&["show", "tea"]),
        (
            "No page \"tea\". Try `brain search tea`.\n".into(),
            String::new(),
            1
        )
    );

    let (out, err, code) = home.run(&["show", "tea", "--json"]);
    assert_eq!((out.as_str(), code), ("", 1));
    holds(&err, &["No page \"tea\"."]);

    // No policy: any folder, any kind, and no summary asked for.
    home.write("drinks/tea.md", "# Green tea\n\nSee [[water]].\n");
    home.write("loose.md", "---\ntags:\n  - one\n---\n# Loose\n");
    let shown = home.brain(&["show", "green", "tea"]);
    holds(
        &shown,
        &[
            "drinks/tea.md\n\n# Green tea",
            "--- links to\n  [[water]]  (missing page)",
        ],
    );
    holds(
        &home.brain(&["map"]),
        &["- [[tea]] — Green tea", "- [[loose]] — Loose"],
    );
    assert_eq!(
        home.check(&[]),
        (
            vec![
                "broken link [[water]] in drinks/tea.md".into(),
                "1 problem(s)".into()
            ],
            1
        )
    );
}

#[test]
fn a_page_shows_its_text_and_what_is_around_it() {
    let (home, _serving) = filled(GOOD);
    let file = |path: &str| home.pages().join(path).display().to_string();

    let boats = home.brain(&["show", "boats"]);
    holds(
        &boats,
        &[
            &format!("{}\n\n---\nkind: topic\n", file("knowledge/boats/boats.md")),
            "\n[until 2099-01-01]\nOak is cheap for now.\n",
            "\n--- links to\n  [[hull]]  (note) A hull's shape\n  [[keel]]  (research) Keels compared\n  \
             [[study]]  (research) A study of boats\n",
            "\n--- linked from\n  [[ada]]",
            "[[project-raft]]  (topic) The raft",
            "[[style]]  (self) Style",
        ],
    );
    assert!(!boats.contains("[[template]]  ") && !boats.contains("--- relationships"));
    // By any of its names; a list item with a comma in it is one alias.
    for name in [
        "knowledge/boats/boats.md",
        "Building boats",
        "SMALL CRAFT",
        "one, two",
    ] {
        assert_eq!(home.brain(&["show", name]), boats, "{name}");
    }

    // A replaced page says so first, and each side reads its own way.
    let old = home.brain(&["show", "old-way"]);
    assert!(
        old.starts_with("Superseded by [[new-way]]  (note) The new way\n"),
        "{old}"
    );
    holds(&old, &["--- relationships\n  superseded by [[new-way]]"]);
    holds(
        &home.brain(&["show", "new-way"]),
        &[
            "--- relationships\n  supersedes [[old-way]]  (note) The old way\n  \
           about [[ada]]  (note) Ada, who steers\n  supported by [[log]]  (source) A ship's log\n",
        ],
    );
    holds(&home.brain(&["show", "yard"]), &["  has part [[ada]]"]);
    holds(
        &home.brain(&["show", "ada"]),
        &["  part of [[yard]]  (note) The yard"],
    );

    let rope = home.brain(&["show", "rope"]);
    assert!(
        rope.starts_with("Expired 2024-02-29, moved from knowledge/crew/rope.md\n"),
        "{rope}"
    );
    holds(
        &rope,
        &[
            "[[long-gone]]  (missing page)",
            "[[crew]]  (topic) Who sails",
        ],
    );

    // A path is that file, also where another page has its slug.
    home.write(
        "knowledge/crew/hull.md",
        "---\nkind: note\nsummary: \"Second\"\n---\n# Second\n",
    );
    let second = home.json(&["show", "knowledge/crew/hull.md"]);
    assert_eq!(second["page"]["summary"], "Second");
    assert_eq!(second["others"], serde_json::json!([]));
    holds(
        &home.brain(&["show", "hull"]),
        &["\"hull\" matches 2 pages: "],
    );

    // What is no page is not found: a map, another file of a project, what
    // is hidden or in no collection.
    for name in ["craft", "docs", "secret", "outside", "FACETS"] {
        assert_eq!(home.run(&["show", name]).2, 1, "{name}");
    }
}

#[test]
fn a_page_reads_back_byte_for_byte() {
    let (home, _serving) = filled(&[GOOD, BAD].concat());
    for (path, text) in GOOD.iter().chain(BAD) {
        let read = home.pages().join(path);
        let is_page = !path.ends_with("FACETS.md")
            && !["knowledge/maps", ".hidden", "loose", "projects/raft/docs"]
                .iter()
                .any(|out| path.starts_with(out))
            && *path != "projects/skiff/plans.md"
            // The other of two pages with one slug.
            && *path != "knowledge/twins/hull.md";
        if is_page {
            let slug = match read.file_stem().unwrap().to_str().unwrap() {
                "README" => "study",
                stem => stem,
            };
            assert_eq!(home.json(&["show", slug])["text"], **text, "{path}");
        }
    }
}

#[test]
fn relationships_are_followed_both_ways() {
    let (home, _serving) = filled(GOOD);
    assert_eq!(
        home.brain(&["relations", "yard", "--hops", "2"]),
        "[[ada]] part of [[yard]]  (knowledge/crew/ada.md)\n  \
         [[new-way]] about [[ada]]  (knowledge/crew/new-way.md)\n"
    );
    let named = |args: &[&str]| -> Vec<(String, String)> {
        let found = home.json(&[&["relations", "new-way"], args].concat());
        (found.as_array().unwrap().iter())
            .map(|one| (one["from"].to_string(), one["type"].to_string()))
            .collect()
    };
    let pair = |from: &str, kind: &str| (format!("\"{from}\""), format!("\"{kind}\""));
    assert_eq!(named(&["--in"]), [pair("log", "supports")]);
    assert_eq!(
        named(&["--out"]),
        [pair("new-way", "supersedes"), pair("new-way", "about")]
    );
    assert_eq!(
        home.brain(&["relations", "boats", "--out"]),
        "[[boats]] has no typed relationships of its own.\n"
    );
    for wrong in [&["--hops", "3"][..], &["--out", "--in"], &["--hops", "two"]] {
        assert_eq!(home.run(&[&["relations", "boats"], wrong].concat()).2, 2);
    }
    assert_eq!(home.run(&["relations", "nothing"]).2, 1);
}

#[test]
fn entities_are_found_by_any_name_and_a_shared_one_asks_which() {
    let (home, _serving) = filled(GOOD);
    assert_eq!(
        home.brain(&["entity"]),
        "organization yard  [note]  The yard\nperson       ada  [note]  Ada, who steers\n\
         product      ada-l  [note]  A boat named for her\n"
    );
    let ada = home.brain(&["entity", "The", "Helm"]);
    assert!(ada.starts_with("Ada Lark  (person)\n"), "{ada}");
    holds(
        &ada,
        &[
            "Also called: ada lark, ada l, the helm\n",
            "--- pages that link to it\n  [[new-way]]  (note) The new way\n",
        ],
    );
    let (out, _, code) = home.run(&["entity", "ada l"]);
    assert_eq!(code, 1);
    holds(
        &out,
        &["\"ada l\" names 2 Entities; ask by slug:\n  person       ada  [note]"],
    );
    // A type narrows it before the name is looked up.
    assert_eq!(home.brain(&["entity", "ada l", "--type", "person"]), ada);
    assert_eq!(home.run(&["entity", "boats"]).2, 1);
    // A link to another page's slug is to that page, whoever's alias it is.
    home.write(
        "knowledge/crew/mate.md",
        "---\nkind: note\nsummary: \"Mate\"\naliases: [\"yard\"]\nentity: person\n---\n# Mate\n",
    );
    home.write(
        "knowledge/crew/asks.md",
        "---\nkind: note\nsummary: \"Asks\"\n---\n# Asks\n\n[[yard]]\n",
    );
    let to = |name: &str| home.json(&["entity", name])[0]["linked_from"].to_string();
    assert!(to("yard").contains("asks") && !to("mate").contains("asks"));
    let (_, err, code) = home.run(&["entity", "--type", "persn"]);
    assert_eq!(code, 2);
    holds(&err, &["one of person, organization"]);
}

#[test]
fn the_map_lists_current_topics_in_the_order_of_the_facets() {
    let (home, _serving) = filled(GOOD);
    let map = home.brain(&["map"]);
    let body = map.split_once("<words>`.\n\n").unwrap().1;
    assert_eq!(
        body,
        "## craft\n\n- [[boats]] — Boats: built slow, \"true\" [always]\n- [[crew]] — Who sails\n\n\
         ## water\n\n- [[boats]] — Boats: built slow, \"true\" [always]\n- [[project-raft]] — The raft\n\n"
    );
    let water = home.brain(&["map", "water"]);
    assert!(water.starts_with("# Brain map: water\n") && !water.contains("[[crew]]"));
}

#[test]
fn a_check_names_everything_wrong_and_nothing_else() {
    let (home, _serving) = filled(GOOD);
    assert_eq!(home.check(&[]), (vec!["ok".into()], 0));
    corpus::write(&home.pages(), BAD);
    let (found, code) = home.check(&[]);
    assert_eq!(code, 1);
    let expected = include_str!("corpus/check.txt");
    assert_eq!(found.join("\n"), expected.trim_end());
}

#[test]
fn a_check_of_what_is_staged_is_about_those_pages() {
    let (home, _serving) = filled(GOOD);
    home.write("knowledge/boats/cites.md",
        "---\nkind: note\nsummary: \"Cites\"\n---\n# Cites\n\nOld: `~/.codex/sessions/2026/11/old.jsonl`.\n");
    home.write(
        "knowledge/boats/by-alias.md",
        "---\nkind: note\nsummary: \"By alias\"\n---\n# By alias\n\nAsk [[The Helm]].\n",
    );
    home.write(
        "evidence/sources/crew/deck.md",
        "---\nkind: source\nsummary: \"Deck\"\naliases: [\"Deck book\"]\n---\n# Deck\n",
    );
    home.git(&["init", "-q"]);
    home.git(&["add", "."]);
    home.git(&["commit", "-qm", "All"]);
    assert_eq!(home.check(&["--staged"]), (vec!["ok".into()], 0));

    // Another's broken page is not this change's.
    home.write(
        "knowledge/boats/theirs.md",
        "---\nkind: note\n---\n# Theirs\n",
    );
    home.write("knowledge/boats/cites.md",
        "---\nkind: note\nsummary: \"Cites\"\n---\n# Cites\n\nOld: `~/.codex/sessions/2026/11/old.jsonl`.\n\n\
         New: `~/.codex/sessions/2026/11/new.jsonl:12`.\n\n\
         Said in `~/.claude/projects/-a/b.jsonl`: \"the rudder came off in the bay\".\n\n\
         See `~/.claude/projects/-a/c.jsonl` and [[log]].\n\nAnd `~/.claude/projects/-a/e.jsonl`, in [[Deck book]].\n\n\
         From `~/.claude/projects/-a/d.jsonl`:\n\n1. \"it floated for an hour and then it did not\"\n");
    home.git(&["add", "knowledge/boats/cites.md"]);
    assert_eq!(
        home.check(&["--staged"]),
        (
            vec![
                "warning: knowledge/boats/cites.md: cites ~/.codex/sessions/2026/11/new.jsonl:12 with \
                 nothing quoted; quote the lines the claim rests on, or keep the file as a source"
                    .into(),
                "ok, 1 warning(s)".into()
            ],
            0
        )
    );
    home.git(&["reset", "-q", "--hard"]);

    // Deleting a page is about the pages that name it, by slug or by alias.
    home.git(&[
        "rm",
        "-q",
        "knowledge/crew/ada.md",
        "knowledge/crew/old-way.md",
    ]);
    let (found, code) = home.check(&["--staged"]);
    assert_eq!(code, 1);
    assert_eq!(
        found,
        [
            "broken link [[The Helm]] in knowledge/boats/by-alias.md",
            "broken link [[ada]] in knowledge/crew/new-way.md",
            "knowledge/crew/new-way.md: about [[ada]] names no page",
            "knowledge/crew/new-way.md: supersedes [[old-way]] names no page",
            "4 problem(s)",
        ]
    );
}

#[test]
fn every_answer_follows_the_files() {
    let (home, _serving) = filled(GOOD);
    home.write(
        "knowledge/crew/cook.md",
        "---\nkind: note\nsummary: \"Cook a\"\n---\n# Cook\n",
    );
    holds(&home.brain(&["show", "cook"]), &["Cook a"]);
    // The same size, within the same tick of the clock.
    home.write(
        "knowledge/crew/cook.md",
        "---\nkind: note\nsummary: \"Cook b\"\n---\n# Cook\n",
    );
    assert_eq!(home.json(&["show", "cook"])["page"]["summary"], "Cook b");
    std::fs::rename(
        home.pages().join("knowledge/crew/cook.md"),
        home.pages().join("evidence/notes/cook.md"),
    )
    .unwrap();
    assert_eq!(
        home.json(&["show", "cook"])["page"]["path"],
        "evidence/notes/cook.md"
    );
    home.remove("evidence/notes/cook.md");
    assert_eq!(home.run(&["show", "cook"]).2, 1);

    // Other rules for the same pages.
    home.write("brain.toml", "summaries = true\n");
    holds(
        &home.check(&[]).0.join("\n"),
        &["loose/outside.md: missing summary"],
    );
    // A rule that does not read keeps the last ones, and is said each time.
    home.write("brain.toml", "sumaries = true\n");
    let (found, code) = home.check(&[]);
    assert!(
        code == 1 && found[0].starts_with("brain.toml: "),
        "{found:?}"
    );
    holds(&found.join("\n"), &["loose/outside.md: missing summary"]);
    home.remove("brain.toml");
    assert!(!home.check(&[]).0.join("\n").contains("missing summary"));
}

#[test]
fn a_page_that_does_not_read_is_named_and_stops_nothing() {
    let (home, _serving) = filled(GOOD);
    let file = home.pages().join("knowledge/crew/latin.md");
    std::fs::write(&file, b"---\nkind: note\n---\n# Caf\xe9\n").unwrap();
    home.write(
        "knowledge/crew/links.md",
        "---\nkind: note\nsummary: \"Links\"\n---\n# Links\n\n[[latin]]\n",
    );
    assert_eq!(
        home.check(&[]),
        (
            vec![
                "knowledge/crew/latin.md: is not UTF-8 text (line 4)".into(),
                "1 problem(s)".into()
            ],
            1
        )
    );
    let (_, err, code) = home.run(&["show", "latin"]);
    assert_eq!(code, 1);
    holds(&err, &["latin.md is not UTF-8 text"]);
    holds(&home.brain(&["show", "crew"]), &["Who sails"]);
    assert_eq!(
        std::fs::read(&file).unwrap(),
        b"---\nkind: note\n---\n# Caf\xe9\n"
    );
}

#[test]
fn a_glossary_that_retires_nothing_is_a_problem() {
    let (home, _serving) = filled(GOOD);
    home.write(
        "brain.toml",
        &format!("glossaries = [\"WORDS.md\"]\n{POLICY}"),
    );
    holds(&home.check(&[]).0[0], &["glossary WORDS.md: "]);
    home.write(
        "WORDS.md",
        "**Raft**\n_Avoid_: float\n\nRetired everywhere: float.\n",
    );
    assert_eq!(home.check(&[]).1, 0);
}

#[test]
fn where_gives_one_bare_path_and_an_old_script_never_gets_another_brain() {
    let home = Home::new();
    let pages = home.brain(&["where", "--pages"]);
    assert_eq!(
        Path::new(pages.trim_end()).canonicalize().unwrap(),
        home.pages().canonicalize().unwrap()
    );
    let all = home.brain(&["where"]);
    holds(&all, &["pages:   ", "\nsources: ", "\nindex:   "]);
    assert_eq!(home.run(&["where", "--pages", "--index"]).2, 2);

    let root = |at: &Path| {
        let mut command = home.command(&["where", "--pages"]);
        command.env("BRAIN_ROOT", at);
        ran(command)
    };
    assert_eq!(root(&home.pages()).0, pages);
    let (out, err, code) = root(home.dir.path());
    assert_eq!((out.as_str(), code), ("", 2));
    holds(&err, &["BRAIN_ROOT is "]);
    let mut serve = home.command(&["serve"]);
    serve.env("BRAIN_ROOT", home.dir.path());
    assert_eq!(ran(serve).2, 2);
}

#[test]
fn read_only_reads_and_refuses_every_write() {
    let (home, _serving) = filled(GOOD);
    let run = |args: &[&str]| {
        let mut command = home.command(args);
        command.env("BRAIN_READ_ONLY", "1");
        ran(command)
    };
    for read in [
        &["map"][..],
        &["show", "boats"],
        &["search", "boats"],
        &["entity"],
        &["relations", "yard"],
        &["check"],
        &["where"],
    ] {
        assert_eq!(run(read).2, 0, "{read:?}");
    }
    for write in [
        &["map", "--write"][..],
        &["commit", "-m", "x", "--all"],
        &["new", "note", "boats", "x"],
        &["add-source", "boats", "x"],
        &["write", "x"],
        &["delete", "boats"],
        &["serve"],
    ] {
        let (_, err, code) = run(write);
        assert_eq!(code, 2, "{write:?}");
        holds(&err, &["BRAIN_READ_ONLY=1 refuses "]);
    }
}

#[test]
fn what_is_not_there_yet_says_so_and_a_wrong_line_is_told_apart() {
    let home = Home::new();
    for later in ["ask", "commit", "new"] {
        let (_, err, code) = home.run(&[later, "x"]);
        let said = format!("brain: this brain does not have {later} yet\n");
        assert_eq!((err, code), (said, 1));
    }
    for wrong in [
        &["shwo"][..],
        &["show"],
        &["search"],
        &["search", "x", "--boats", "--crew"],
        &["search", "x", "--limit", "-1"],
        &["map", "a", "b"],
        &["map", "--all"],
    ] {
        assert_eq!(home.run(wrong).2, 2, "{wrong:?}");
    }
    holds(&home.brain(&[]), &["usage:"]);
    assert_eq!(home.run(&["entity", "--type", "--json"]).2, 2);
    let version = concat!("brain ", env!("CARGO_PKG_VERSION"));
    assert!(home.brain(&["--version"]).starts_with(version));
}

#[test]
fn a_search_finds_pages_and_says_how_well() {
    let (home, _serving) = filled(GOOD);
    home.write(
        "brain.toml",
        &format!("glossaries = [\"WORDS.md\"]\n{POLICY}"),
    );
    home.write("WORDS.md", "Renamed: Vessel is now small craft.\n");
    home.write(
        "knowledge/crew/watch.md",
        &format!(
            "---\nkind: note\nsummary: \"Who wakes whom\"\nexpires: 2099-01-01\n---\n# Watches\n\n{}\n\
             ## At night\n\nTwo hands stand the dog watch and log the soundings.\n\n\
             ## In fog\n\nRing the bell.\n\n## In port\n\nSleep.\n\n## Under way\n\nAllow for drift.\n",
            "The river was calm all day.\n".repeat(300)
        ),
    );
    let search = |args: &[&str]| home.brain(&[&["search"], args].concat());
    let started = Instant::now();
    while search(&["soundings"]).lines().count() < 2 || !search(&["vessel"]).contains("is now") {
        assert!(started.elapsed() < PATIENCE, "a new page is never found");
        std::thread::sleep(Duration::from_millis(20));
    }

    assert_eq!(
        search(&["dog", "soundings"]),
        "watch  [note]  Who wakes whom (until 2099-01-01)\n    knowledge/crew/watch.md\n    \
         Section: At night\n    Match, 100% term coverage\n    \
         ## At night Two hands stand the »dog« watch and log the »soundings«.\n"
    );
    let old = search(&["old", "way"]);
    holds(
        &old,
        &[
            "old-way  [note]  The old way",
            "    Superseded by [[new-way]]\n",
        ],
    );

    // A misspelt word finds the nearest; a word none is near finds nothing.
    let near = search(&["drfit"]);
    assert!(
        near.starts_with(
            "Nothing matches \"drfit\" closely. Try other words, an alias, or `brain map`.\n\
             No result matches all search terms.\nwatch  [note]"
        ),
        "{near}"
    );
    assert_eq!(search(&["qqqqqqqq"]).lines().count(), 1);
    holds(
        &search(&["vessel"]),
        &["vessel is now small craft; searching both.\nboats  [topic]"],
    );

    // In one collection, of one kind, and what no longer holds.
    let slugs = |args: &[&str]| -> Vec<String> {
        let found = home.json(&[&["search"], args].concat());
        (found["found"].as_array().unwrap().iter())
            .map(|found| found["page"]["slug"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(slugs(&["boats", "--self"]), ["style"]);
    assert_eq!(slugs(&["boats", "--in", "projects"]), ["project-raft"]);
    assert_eq!(
        slugs(&["boats", "--kind", "topic", "--facet", "craft"]),
        ["boats"]
    );
    assert_eq!(slugs(&["boats", "--limit", "1"]), ["boats"]);
    assert!(slugs(&["rope"]).is_empty());
    assert_eq!(slugs(&["rope", "--expired"]), ["rope"]);
    let (_, err, code) = home.run(&["search", "boats", "--slef"]);
    assert_eq!(code, 2);
    holds(
        &err,
        &["no collection slef; this brain has evidence, knowledge, projects, self"],
    );

    // One line each, with the rest on error output.
    let (out, err, code) = home.run(&["search", "drfit", "--brief"]);
    assert_eq!(
        (out.as_str(), code),
        (
            "watch  [note]  knowledge/crew/watch.md  (weak) Who wakes whom (until 2099-01-01)\n",
            0
        )
    );
    holds(&err, &["Nothing matches"]);
}

#[test]
fn another_machine_reads_the_brain_at_its_home() {
    let (home, _serving) = filled(GOOD);
    let at = std::fs::read_to_string(home.config().join("data/listen")).unwrap();
    let away = Home::of(&format!("[server]\nhome = \"{}\"\n", at.trim()));
    assert_eq!(
        away.brain(&["show", "boats"]),
        home.brain(&["show", "boats"])
    );
    for local in [&["where", "--pages"][..], &["check", "--staged"]] {
        let (out, err, code) = away.run(local);
        assert_eq!((out.as_str(), code), ("", 1));
        holds(&err, &["its pages are there"]);
    }
}

#[test]
fn a_development_brain_runs_beside_the_installed_one() {
    let (home, _serving) = filled(GOOD);
    let child = (home.command(&["serve", "--dev", "dev"]))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _dev = Serving(child);
    let file = home.dir.path().join("dev/dev.toml");
    let map = || {
        let mut command = home.command(&["map"]);
        command.env("AHJO_BRAIN", &file);
        ran(command)
    };
    let started = Instant::now();
    while map().2 != 0 {
        assert!(started.elapsed() < PATIENCE, "the server never answered");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!map().0.contains("[[boats]]"));
    holds(&home.brain(&["map"]), &["[[boats]]"]);
}
