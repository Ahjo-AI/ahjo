//! Ahjo Brain through its own program, over a folder of Markdown: nothing
//! but `brain` and, for what is staged, Git.

mod agent;
mod apps;
mod ask;
mod backup;
mod connector;
mod corpus;
mod days;
mod limits;
mod mixed;
mod signs;
mod sum_up;
#[cfg(unix)]
mod take_out;
mod tend;
#[cfg(unix)]
mod used;
mod writes;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use corpus::{BAD, GOOD, POLICY};
use serde_json::{Value, json};

/// How long a step may take on a busy machine.
const PATIENCE: Duration = Duration::from_secs(60);

/// What a command printed, its error output and its exit code.
type Ran = (String, String, i32);

/// A home of the test's own, with one brain's file in it.
struct Home {
    dir: tempfile::TempDir,
    /// Its brain's, that no other test's has: a killed server's port can be
    /// given to another test's, which then refuses what was meant for this
    /// one (ahjo-boof).
    name: String,
    #[cfg(unix)]
    _cut_off: CutOff,
}

/// Ends what serves a home, and removes the home, when the test is killed.
/// What a fake agent waits for ends with the home, so that nothing keeps the
/// heavy slot the test ran in (ahjo-o028).
#[cfg(unix)]
struct CutOff(ahjo_testkit::warden::Warden);

#[cfg(unix)]
impl CutOff {
    fn new(home: &Path) -> CutOff {
        let script = r#"for it in /proc/[0-9]*; do
            [ "$(readlink "$it/cwd")" != "$1" ] || kill -9 "${it#/proc/}"
        done
        rm -rf "$1""#;
        CutOff(ahjo_testkit::warden::Warden::new(
            script,
            &[home.as_os_str()],
        ))
    }
}

#[cfg(unix)]
impl Drop for CutOff {
    /// The test ended by itself, and has done all this.
    fn drop(&mut self) {
        self.0.dismiss();
    }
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
        std::fs::write(home.file(), file).unwrap();
        home
    }

    fn of(text: &str) -> Home {
        static MADE: AtomicUsize = AtomicUsize::new(0);
        let made = MADE.fetch_add(1, Ordering::Relaxed);
        Home::named(format!("test-{}-{made}", std::process::id()), text)
    }

    fn named(name: String, text: &str) -> Home {
        let dir = tempfile::tempdir().unwrap();
        let home = Home {
            #[cfg(unix)]
            _cut_off: CutOff::new(dir.path()),
            dir,
            name,
        };
        std::fs::create_dir_all(home.config()).unwrap();
        std::fs::write(home.file(), text).unwrap();
        home
    }

    /// Another machine, on which this brain is known by where it is served.
    fn away(&self) -> Home {
        let at = std::fs::read_to_string(self.config().join("data/listen")).unwrap();
        let text = format!("[server]\nhome = \"{}\"\n", at.trim());
        Home::named(self.name.clone(), &text)
    }

    /// Its brain's file.
    fn file(&self) -> PathBuf {
        self.config().join(format!("{}.toml", self.name))
    }

    /// What a command says while its server is not there.
    fn is_down(&self) -> String {
        format!("brain: Ahjo Brain \"{}\" is not running\n", self.name)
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
        command.env("GIT_CONFIG_NOSYSTEM", "1");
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

    /// As [`Home::command`], run by an agent in the tmux session `lead`.
    #[cfg(unix)]
    fn by_an_agent(&self, args: &[&str]) -> Command {
        use std::os::unix::fs::PermissionsExt;
        let tmux = self.dir.path().join("tmux");
        let said = "lead\\t$3\\tcodex\\n";
        std::fs::write(&tmux, format!("#!/bin/sh\nprintf '{said}'\n")).unwrap();
        std::fs::set_permissions(&tmux, PermissionsExt::from_mode(0o755)).unwrap();
        let mut command = self.command(args);
        (command.env("AHJO_TMUX", tmux)).envs([("TMUX", "/none,1,0"), ("TMUX_PANE", "%1")]);
        command
    }

    /// What `check` says, a line each, with its exit code.
    fn check(&self, args: &[&str]) -> (Vec<String>, i32) {
        let (out, err, code) = self.run(&[&["check"], args].concat());
        assert_eq!(err, "");
        (out.lines().map(str::to_owned).collect(), code)
    }

    /// Serves the pages, all of them in the index.
    fn serve(&self) -> Serving {
        let serving = self.serve_at_once();
        let started = Instant::now();
        // A search that fails is for the test to find.
        let is_partial = || {
            let (out, _, code) = self.run(&["search", "pages", "--json"]);
            let said: Value = serde_json::from_str(&out).unwrap_or_default();
            code == 0 && !said["partial"].is_null()
        };
        while is_partial() {
            assert!(started.elapsed() < PATIENCE, "the index is never whole");
            std::thread::sleep(Duration::from_millis(10));
        }
        serving
    }

    /// Serves the pages from when it first answers, most not in the index yet.
    fn serve_at_once(&self) -> Serving {
        self.serve_by(self.command(&["serve"]))
    }

    fn serve_by(&self, command: Command) -> Serving {
        self.serve_until(command, &["map"])
    }

    /// Returns once `asked` is answered.
    fn serve_until(&self, mut command: Command, asked: &[&str]) -> Serving {
        let said = self.dir.path().join("server-said");
        let log = std::fs::File::create(&said).unwrap();
        let child = command.stderr(log).spawn().unwrap();
        let mut serving = Serving(child);
        let started = Instant::now();
        while self.run(asked).2 != 0 {
            let ended = serving.0.try_wait().unwrap();
            assert!(
                ended.is_none() && started.elapsed() < PATIENCE,
                "the server never answered ({ended:?}):\n{}",
                std::fs::read_to_string(&said).unwrap()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        serving
    }

    /// What the server says of itself.
    fn health(&self) -> Value {
        use std::io::{Read, Write};
        let at = std::fs::read_to_string(self.config().join("data/listen")).unwrap();
        let mut stream = std::net::TcpStream::connect(at.trim()).unwrap();
        write!(
            stream,
            "GET /api/health HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            at.trim()
        )
        .unwrap();
        let mut said = String::new();
        stream.read_to_string(&mut said).unwrap();
        serde_json::from_str(said.split_once("\r\n\r\n").unwrap().1).unwrap()
    }

    fn git(&self, args: &[&str]) -> String {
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
        String::from_utf8_lossy(&done.stdout).into_owned()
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

/// A brain of made-up pages, in a repository with all of them committed.
fn in_git(pages: &[(&str, &str)]) -> Home {
    let home = Home::new();
    corpus::write(&home.pages(), pages);
    home.write("brain.toml", POLICY);
    home.git(&["init", "-q", "-b", "main"]);
    home.git(&["config", "user.name", "Robin"]);
    home.git(&["config", "user.email", "robin@example.invalid"]);
    home.git(&["add", "-A"]);
    home.git(&["commit", "-q", "-m", "first"]);
    home
}

const NOTE: &str = "---\nkind: note\nsummary: \"A note\"\n---\n# A note\n";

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
    assert_eq!((err, code), (home.is_down(), 1));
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
            "drinks/tea.md\nversion ",
            "\n\n# Green tea",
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
            &format!("{}\nversion ", file("knowledge/boats/boats.md")),
            "\n\n---\nkind: topic\n",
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
fn a_glossary_that_retires_nothing_is_a_problem_but_stops_no_commit() {
    let home = in_git(GOOD);
    let _serving = home.serve();
    home.write(
        "brain.toml",
        &format!("glossaries = [\"WORDS.md\"]\n{POLICY}"),
    );
    holds(&home.check(&[]).0[0], &["glossary WORDS.md: "]);
    holds(
        &home.brain(&["commit", "-m", "Words", "brain.toml"]),
        &["committed 1 file", "warning: glossary WORDS.md: "],
    );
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
        &["kept"],
        &["signs"],
        &["status"],
    ] {
        assert_eq!(run(read).2, 0, "{read:?}");
    }
    for write in [
        &["map", "--write"][..],
        &["commit", "-m", "x", "--all"],
        &["new", "note", "boats", "x"],
        &["add-source", "boats", "x"],
        &["write", "x"],
        &["edit", "boats"],
        &["delete", "boats"],
        &["move", "boats", "x"],
        &["kept", "--clear"],
        &["signs", "--holds", "x"],
        &["settle", "x", "--undo"],
        &["pull"],
        &["mcp"],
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
    let (_, err, code) = home.run(&["map", "--write"]);
    let said = "brain: this brain does not have map --write yet\n";
    assert_eq!((err.as_str(), code), (said, 1));
    for wrong in [
        &["shwo"][..],
        &["show"],
        &["search"],
        &["ask"],
        &["search", "x", "--boats", "--crew"],
        &["search", "x", "--limit", "-1"],
        &["map", "a", "b"],
        &["map", "--all"],
        &["new", "note", "boats"],
        &["write", "x.md"],
        &["edit", "boats", "-m", "x", "--old", "a"],
        &["settle", "x", "--undo", "--finish"],
        &["kept", "--clear", "--discard", "x"],
        &["signs", "--by", "Robin"],
        &["pull", "x"],
        &["status", "x"],
    ] {
        assert_eq!(home.run(wrong).2, 2, "{wrong:?}");
    }
    holds(&home.brain(&[]), &["usage:"]);
    assert_eq!(home.run(&["entity", "--type", "--json"]).2, 2);
    let version = concat!("brain ", env!("CARGO_PKG_VERSION"));
    assert!(home.brain(&["--version"]).starts_with(version));
}

#[test]
fn a_section_that_a_search_named_is_shown_alone() {
    let home = in_git(GOOD);
    let text = format!(
        "{NOTE}\nSee [[hull]]. {}\n\n## At night\n\nTwo hands stand the dog watch.\n\n\
         <!-- expires: 2099-01-01 -->\nRing twice.\n\n## Twice\n\n## Twice\n",
        "The river was calm all day. ".repeat(4000)
    );
    home.write("knowledge/boats/watch.md", &text);
    home.write("knowledge/boats/oakum.md", NOTE);
    home.commit_at("2031-02-03T12:00:00Z", "Of the watch");
    let _serving = home.serve();
    holds(
        &home.brain(&["search", "dog", "watch"]),
        &["\n    Last changed 2031-02-03\n    Section: At night\n"],
    );
    holds(
        &home.brain(&["search", "dog", "watch", "--brief"]),
        &[
            " | section \"At night\": ",
            "stand the dog watch.",
            " (changed 2031-02-03)\n",
        ],
    );
    let shown = home.brain(&["show", "watch", "--section", "At night"]);
    let of = text.chars().count();
    holds(
        &shown,
        &[
            "section \"At night\", from line 9: ",
            &format!(" of the page's {of} characters\n\n## At night\n\nTwo hands"),
            "\n[until 2099-01-01]\nRing twice.\n",
        ],
    );
    for left_out in ["hull", "Twice", "\nversion "] {
        assert!(!shown.contains(left_out), "{left_out} in:\n{shown}");
    }
    for (name, why) in [("Twice", "has 2 sections"), ("Noon", "has no section")] {
        let (out, err, code) = home.run(&["show", "watch", "--section", name]);
        assert_eq!((out.as_str(), code), ("", 1));
        holds(
            &err,
            &[
                why,
                "\nAt night  (line 9)\nTwice  (line 16)\nTwice  (line 18)\n",
            ],
        );
    }
    let (_, err, _) = home.run(&["show", "oakum", "--section", "Noon"]);
    holds(&err, &["the page has no section \"Noon\", nor any other"]);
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
            "watch  [note]  knowledge/crew/watch.md  (weak) Who wakes whom | section \"Under way\": \
             Allow for drift. (until 2099-01-01)\n",
            0
        )
    );
    holds(&err, &["Nothing matches"]);
}

#[test]
fn a_search_can_be_narrowed_to_what_goes_by_a_name() {
    let lesson =
        "---\nkind: note\nfacets: [design]\norigin: raft\n---\n# Knots\n\nThe rope holds.\n";
    let (home, _serving) = filled(&[
        (
            "projects/raft/project-raft.md",
            "# Plan\n\nThe rope is hemp.\n",
        ),
        (
            "evidence/raft/2031-02-03/r1.md",
            "# Which rope\n\nHemp rope.\n",
        ),
        ("knowledge/crew/knots.md", lesson),
        (
            "knowledge/crew/raft-trip.md",
            "# Trip\n\nThe raft had rope.\n",
        ),
        ("self/rope.md", "# Rope\n\nA rope for the swing.\n"),
    ]);
    let slugs = |args: &[&str]| -> Vec<String> {
        let found = home.json(&[&["search", "rope"], args].concat());
        let mut slugs: Vec<String> = (found["found"].as_array().unwrap().iter())
            .map(|found| found["page"]["slug"].as_str().unwrap().to_owned())
            .collect();
        slugs.sort();
        slugs
    };
    assert_eq!(
        slugs(&[]),
        ["knots", "project-raft", "r1", "raft-trip", "rope"]
    );
    // By folder, by origin, and not by what the text speaks of.
    assert_eq!(slugs(&["--about", "raft"]), ["knots", "project-raft", "r1"]);
    assert_eq!(slugs(&["--about", "Raft"]).len(), 3);
    // Each name narrows further.
    assert_eq!(slugs(&["--about", "raft", "--about", "design"]), ["knots"]);
    assert_eq!(slugs(&["--about", "raft", "--projects"]), ["project-raft"]);

    // It says what it went through, also where nothing is found.
    let told = "Searched only the 3 of 5 pages that go by raft (folder, origin or facet). \
                Leave out --about to search them all.\n";
    let (out, _, _) = home.run(&["search", "rope", "--about", "raft"]);
    assert!(out.starts_with(told), "{out}");
    // And names what is close but filed elsewhere.
    holds(&out, &["Close matches outside it: rope.\n"]);
    // What a limit cuts off is not outside.
    let found = home.json(&["search", "rope", "--about", "raft", "--limit", "1"]);
    assert_eq!(found["covered"]["outside"], json!(["rope"]));
    let (_, err, _) = home.run(&["search", "qqqqqqqq", "--about", "raft", "--brief"]);
    assert!(err.starts_with(told), "{err}");
    let (out, err, _) = home.run(&["search", "rope", "--brief"]);
    assert!(!(out + &err).contains("Searched only"));

    // The names there are, each once, where it is nearest to the top; no days.
    assert_eq!(
        home.brain(&["search", "--about"]),
        "facets: design 1\nknowledge: crew 2\nprojects: raft 3\n"
    );
    let (_, err, code) = home.run(&["search", "rope", "--about", "rfat"]);
    assert_eq!(code, 2);
    holds(
        &err,
        &["no page goes by \"rfat\": `brain search --about` lists the names there are"],
    );
    let (_, err, code) = home.run(&["search", "rope", "--about"]);
    assert_eq!(code, 2);
    holds(&err, &["`brain search --about` lists the names"]);
}

#[test]
fn another_machine_reads_the_brain_at_its_home() {
    let (home, _serving) = filled(GOOD);
    let away = home.away();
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
fn another_tests_server_at_the_same_address_refuses_it() {
    let (home, _serving) = filled(GOOD);
    let other = Home::new();
    let listens = |home: &Home| home.config().join("data/listen");
    std::fs::create_dir_all(other.config().join("data")).unwrap();
    std::fs::copy(listens(&home), listens(&other)).unwrap();
    let (out, err, code) = other.run(&["map"]);
    assert_eq!((out.as_str(), code), ("", 1));
    holds(&err, &[&home.name, &other.name]);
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

#[test]
fn many_commit_at_once_and_each_is_found_when_it_returns() {
    let home = in_git(GOOD);
    let _serving = home.serve();
    let commit = |at: usize| {
        let path = format!("knowledge/crew/hand{at}.md");
        home.write(&path, &format!("{NOTE}\nThe word is quarterdeck{at}.\n"));
        home.command(&["commit", "-m", &format!("hand {at}"), &path])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let running: Vec<Child> = (0..20).map(commit).collect();
    // Beside them, a person stages and commits with Git.
    let mut own = 0;
    for at in 0..20 {
        let path = format!("knowledge/crew/own{at}.md");
        home.write(&path, NOTE);
        let started = Instant::now();
        let try_git = |args: &[&str]| {
            (Command::new("git").arg("-C").arg(home.pages()).args(args))
                .env("GIT_CONFIG_GLOBAL", home.dir.path().join("none"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap()
                .status
                .success()
        };
        while !try_git(&["add", &path]) || !try_git(&["commit", "-q", "-m", "own", "--", &path]) {
            assert!(started.elapsed() < PATIENCE, "Git was kept out");
            std::thread::sleep(Duration::from_millis(5));
        }
        own += 1;
    }
    for child in running {
        let done = child.wait_with_output().unwrap();
        let said = String::from_utf8_lossy(&done.stdout).into_owned();
        let is_done = done.status.success() && said.starts_with("committed 1 file(s)\n");
        assert!(is_done, "{said}{done:?}");
    }
    let log = home.git(&["log", "--format=%s"]);
    let count = |subject: &str| log.lines().filter(|line| *line == subject).count();
    assert!((0..20).all(|at| count(&format!("hand {at}")) == 1), "{log}");
    assert_eq!((count("own"), log.lines().count()), (own, 41));
    assert_eq!(home.git(&["status", "--porcelain"]), "");
    assert!(!home.pages().join(".git/index.lock").exists());
    home.git(&["fsck", "--strict", "--no-dangling"]);

    let path = "knowledge/crew/last.md";
    home.write(path, &format!("{NOTE}\nThe word is forecastle.\n"));
    home.brain(&["commit", "-m", "last", path]);
    holds(&home.run(&["search", "forecastle"]).0, &[path]);
}

#[test]
fn a_commit_says_what_became_of_it() {
    let home = in_git(GOOD);
    home.write("knowledge/crew/new.md", NOTE);
    home.write("knowledge/crew/wrong.md", &format!("{NOTE}[[nowhere]]\n"));
    let commit = |args: &[&str]| home.run(&[&["commit", "-m", "a change"], args].concat());
    assert_eq!(commit(&["--all"]), (String::new(), home.is_down(), 1));
    let _serving = home.serve();

    let (_, err, code) = commit(&[]);
    assert_eq!(code, 2);
    holds(
        &err,
        &[
            "brain: name the paths you changed: brain commit -m <message> <paths>\n",
            "other agents' work):\nknowledge/crew/new.md\nknowledge/crew/wrong.md\n",
        ],
    );
    assert_eq!(home.run(&["commit", "--all"]).2, 2);
    assert_eq!(commit(&["--all", "brain.toml"]).2, 2);
    assert_eq!(commit(&["knowledge/nowhere.md"]).2, 2);

    let (out, err, code) = commit(&["--all"]);
    assert_eq!((out.as_str(), code), ("", 1));
    holds(
        &err,
        &[
            "(nothing was committed):\n",
            "broken link [[nowhere]] in knowledge/crew/wrong.md\n",
        ],
    );
    let new = "knowledge/crew/new.md";
    let done = home.json(&["commit", "-m", "a change", new]);
    let head = home.git(&["rev-parse", "HEAD"]);
    assert_eq!(done["commit"], head.trim());
    assert_eq!(done["files"], serde_json::json!([new]));
    assert_eq!(
        commit(&[new]),
        ("nothing to commit\n".into(), String::new(), 0)
    );

    // Deleted, with a page that links to it still there.
    let hull = GOOD.iter().find(|(path, _)| path.ends_with("/hull.md"));
    let (hull, _) = hull.unwrap();
    home.remove(hull);
    let (_, err, code) = commit(&[hull]);
    assert_eq!(code, 1);
    holds(&err, &["broken link [[hull]] in knowledge/boats/boats.md"]);

    let refused = (home.command(&["commit", "-m", "x", new]))
        .env("BRAIN_READ_ONLY", "1")
        .output()
        .unwrap();
    assert_eq!(refused.status.code(), Some(2));
}

/// Somebody who never set Git up saves pages all the same: a commit is by
/// their account, and by whatever Git does know of them. Nothing is written
/// to their settings.
#[test]
fn a_page_is_saved_where_git_does_not_know_who_the_user_is() {
    let made = "robin smith <robin-smith@localhost>";
    let known = "Robin <robin-smith@localhost>";
    for (settings, by) in [
        (&["user.useConfigOnly=true"][..], Some(made)),
        (&["user.useConfigOnly=true", "user.name=Robin"], Some(known)),
        // Git may then know a name from the machine.
        (&[], None),
    ] {
        let home = Home::new();
        home.git(&["init", "-q", "-b", "main"]);
        for setting in settings {
            let (name, value) = setting.split_once('=').unwrap();
            home.git(&["config", name, value]);
        }
        let config = home.pages().join(".git/config");
        let before = std::fs::read_to_string(&config).unwrap();
        let mut command = home.command(&["serve"]);
        command.env("USER", "robin smith");
        let _serving = home.serve_by(command);
        for page in ["first.md", "second.md"] {
            let from = home.dir.path().join("text");
            std::fs::write(&from, "# A page\n").unwrap();
            let from = from.to_str().unwrap();
            home.brain(&["write", page, "-m", "A page", "--new", "--file", from]);
        }
        let said = home.git(&["log", "--format=%an <%ae>|%cn <%ce>"]);
        assert_eq!(said.lines().count(), 2, "{said}");
        if let Some(by) = by {
            assert_eq!(said, format!("{by}|{by}\n").repeat(2));
        }
        assert_eq!(std::fs::read_to_string(&config).unwrap(), before);
        assert!(!home.dir.path().join(".gitconfig").exists());
    }
}

/// The same for the commit that joins a pull with what is here.
#[test]
fn a_pull_is_joined_where_git_does_not_know_who_the_user_is() {
    let home = Home::new();
    home.git(&["init", "-q", "-b", "main"]);
    home.git(&["config", "user.useConfigOnly", "true"]);
    let mut command = home.command(&["serve"]);
    command.env("USER", "robin");
    let _serving = home.serve_by(command);
    let text = home.dir.path().join("text");
    std::fs::write(&text, "# A page\n").unwrap();
    let text = text.to_str().unwrap();
    let write = |page| home.brain(&["write", page, "-m", page, "--new", "--file", text]);
    write("first.md");
    let folder = |name: &str| home.dir.path().join(name).to_str().unwrap().to_owned();
    let (remote, other) = (folder("remote.git"), folder("other"));
    home.git(&["clone", "-q", "--bare", ".", &remote]);
    home.git(&["clone", "-q", &remote, &other]);
    let theirs = ["commit", "-q", "--allow-empty", "-m", "theirs"];
    home.git(&[&["-C", other.as_str()][..], &theirs].concat());
    home.git(&["-C", &other, "push", "-q", "origin", "main"]);
    write("second.md");
    // Only now, so that the server has nothing to push before the pull.
    home.git(&["remote", "add", "origin", &remote]);
    home.git(&["config", "branch.main.remote", "origin"]);
    home.git(&["config", "branch.main.merge", "refs/heads/main"]);
    home.brain(&["pull"]);
    let joined = home.git(&["log", "-1", "--merges", "--format=%an <%ae>|%cn <%ce>"]);
    let by = "robin <robin@localhost>";
    assert_eq!(joined, format!("{by}|{by}\n"));
}

/// A `git` that kills the server it runs under, once HEAD has moved.
#[cfg(unix)]
#[test]
fn a_server_killed_while_it_commits_is_settled_by_the_next_or_by_repair() {
    use std::os::unix::fs::PermissionsExt;
    for by_repair in [true, false] {
        let home = in_git(GOOD);
        assert_eq!(home.brain(&["repair"]), "nothing to repair\n");
        let path = "knowledge/crew/new.md";
        home.write(path, NOTE);
        let programs = home.dir.path().join("programs");
        std::fs::create_dir(&programs).unwrap();
        let real = std::env::var("PATH").unwrap();
        let script = format!(
            "#!/bin/sh\nPATH='{real}'\ngit \"$@\"; code=$?\n\
             case \" $* \" in *\" update-ref \"*) kill -9 $PPID; sleep 0.3;; esac\nexit $code\n"
        );
        let git = programs.join("git");
        std::fs::write(&git, script).unwrap();
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut serving = Serving(
            (home.command(&["serve"]))
                .env("PATH", format!("{}:{real}", programs.display()))
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let started = Instant::now();
        while home.run(&["map"]).2 != 0 {
            assert!(started.elapsed() < PATIENCE, "the server never answered");
            std::thread::sleep(Duration::from_millis(10));
        }
        let (_, err, code) = home.run(&["repair"]);
        assert_eq!(code, 1);
        holds(&err, &["is in use by the Ahjo Brain server"]);

        let (_, err, code) = home.run(&["commit", "-m", "a change", path]);
        assert_eq!(code, 1);
        holds(&err, &["it may still do page_commit"]);
        serving.0.wait().unwrap();
        assert!(home.pages().join(".git/index.lock").exists());
        assert_ne!(home.git(&["diff", "--cached", "--name-only"]), "");
        if by_repair {
            // Its Git may be at work yet, and is waited for.
            let said = home.brain(&["repair"]);
            holds(&said, &["was interrupted once it was made"]);
            assert_eq!(home.brain(&["repair"]), "nothing to repair\n");
        } else {
            let _serving = home.serve();
            let path = "knowledge/crew/second.md";
            home.write(path, NOTE);
            home.brain(&["commit", "-m", "another", path]);
        }
        assert!(!home.pages().join(".git/index.lock").exists());
        assert_eq!(home.git(&["status", "--porcelain"]), "");
        holds(&home.git(&["log", "--format=%s"]), &["a change\nfirst\n"]);
    }
}

#[test]
fn a_miss_keeps_every_lead_and_says_how_to_read_the_details() {
    let (home, _serving) = filled(&[
        ("self/one.md", "# Mast"),
        ("self/two.md", "# Mast"),
        ("self/three.md", "# Mast"),
        ("self/four.md", "# Mast"),
    ]);
    let query = "mast qqqqqqqq zzzzzzzz";
    let (out, err, code) = home.run(&["search", query, "--brief"]);
    assert_eq!(code, 0);
    assert_eq!(out.lines().count(), 4, "{out} {err}");
    holds(&err, &["Nothing matches", "--limit 4"]);
    let (all, warnings, code) = home.run(&["search", query, "--brief", "--limit", "4"]);
    assert_eq!(code, 0);
    holds(&warnings, &["Nothing matches"]);
    assert_eq!(all.lines().count(), 4);
    assert_eq!(
        all.lines().take(3).collect::<Vec<_>>(),
        out.lines().take(3).collect::<Vec<_>>()
    );
    assert_eq!(
        home.brain(&["search", query])
            .matches("Weak match,")
            .count(),
        3
    );
    let json = home.json(&["search", query]);
    assert_eq!(json["found"].as_array().unwrap().len(), 4);
    assert_eq!(
        home.brain(&["search", "mast", "--brief"]).lines().count(),
        4
    );
}

#[test]
fn a_lead_by_its_title_alone_names_no_section() {
    let text = format!(
        "# Spars\n\n{}\n## Deck\n\nThe mast stands.\n",
        "The river was calm all day.\n".repeat(300)
    );
    // A word that every section holds would tell none from its page.
    let other = "# Keel\n\n## Below\n\nIt is oak, and it is wet.\n";
    let (home, _serving) = filled(&[
        ("self/one.md", &text),
        ("self/two.md", &text),
        ("self/three.md", &text),
        ("self/four.md", &text),
        ("self/five.md", other),
        ("self/six.md", other),
        ("self/seven.md", other),
        ("self/eight.md", other),
    ]);
    let (out, _, code) = home.run(&["search", "mast qqqqqqqq zzzzzzzz", "--brief"]);
    assert_eq!(code, 0);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 4, "{out}");
    for line in &lines[..3] {
        assert!(
            line.ends_with("| section \"Deck\": The mast stands."),
            "{out}"
        );
    }
    assert!(lines[3].ends_with("  (weak) Spars"), "{out}");
}
