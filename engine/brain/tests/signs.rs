//! Signs that a page may be wrong, and when they are new ones.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use ahjo_brain_engine::{Brain, Places, Sign, SignKind};

struct Home(tempfile::TempDir);

const WOOD: &str = "boats/wood.md";

impl Home {
    /// A brain whose pages link files under the folder `host`, which has
    /// `plan.txt`; those under `host/scratch` come and go.
    fn new() -> Home {
        let home = Home(tempfile::tempdir().unwrap());
        fs::create_dir_all(home.pages()).unwrap();
        fs::create_dir_all(home.host()).unwrap();
        fs::write(home.host().join("plan.txt"), "").unwrap();
        home.git(&["init", "-q", "-b", "main"], "2031-01-01");
        let host = home.host().display().to_string();
        let policy = format!(
            "inbox = \"inbox\"\nhost_links = ['{host}']\nvolatile = ['{host}/scratch/\\S*']\n\
             [kinds.log]\nrecord = true\n"
        );
        fs::write(home.pages().join("brain.toml"), policy).unwrap();
        home
    }

    fn pages(&self) -> PathBuf {
        self.0.path().join("repo/pages")
    }

    fn host(&self) -> PathBuf {
        self.0.path().join("host")
    }

    fn open(&self) -> Brain {
        Brain::open(&Places {
            pages: self.pages(),
            sources: self.0.path().join("sources"),
            index: self.0.path().join("index"),
            model: None,
            policy: String::new(),
        })
        .unwrap()
    }

    /// Writes a page, `HOST` in it being that folder, without a commit.
    fn put(&self, path: &str, text: &str) {
        let file = self.pages().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let host = self.host().display().to_string();
        fs::write(file, text.replace("HOST", &host)).unwrap();
    }

    fn write(&self, path: &str, text: &str, day: &str) {
        self.put(path, text);
        self.git(&["add", "-A"], day);
        self.git(&["commit", "-q", "-m", "Write"], day);
    }

    fn git(&self, args: &[&str], day: &str) {
        let time = format!("{day}T12:00:00Z");
        let done = Command::new("git")
            .arg("-C")
            .arg(self.0.path().join("repo"))
            .args(["-c", "user.name=Robin"])
            .args(["-c", "user.email=robin@example.invalid"])
            .args(args)
            .env("GIT_AUTHOR_DATE", &time)
            .env("GIT_COMMITTER_DATE", &time)
            .env("GIT_CONFIG_GLOBAL", self.0.path().join("none"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output();
        let done = done.unwrap();
        let said = String::from_utf8_lossy(&done.stderr).into_owned();
        assert!(done.status.success(), "git {args:?}: {said}");
    }
}

#[test]
fn a_list_that_git_cannot_date_is_an_error_and_not_a_shorter_one() {
    let home = Home::new();
    home.write("desk/ab12.md", &ask(&["2031-02-04"]), "2031-02-04");
    let text = format!("{NOTE}Oak, as [[ab12]] says.\n");
    home.write(WOOD, &text, "2031-02-05");
    home.write(
        "desk/ab12.md",
        &ask(&["2031-02-04", "2031-02-07"]),
        "2031-02-07",
    );
    // A page that no commit has is no failure.
    home.put("boats/new.md", &text);
    assert_eq!(told(&home, &found(&home.open())), ["boats/wood.md:6 ab12"]);

    // What the commit that wrote the line had is lost.
    let git = home.0.path().join("repo/.git");
    let said = Command::new("git")
        .arg("--git-dir")
        .arg(&git)
        .args(["rev-parse", "HEAD~1^{tree}"])
        .output()
        .unwrap();
    let hash = String::from_utf8(said.stdout).unwrap();
    let (folder, file) = hash.trim().split_at(2);
    fs::remove_file(git.join("objects").join(folder).join(file)).unwrap();
    let error = home.open().signs().unwrap_err();
    assert!(error.message.contains("git blame failed"), "{error:?}");
}

/// A folder that cannot be looked into, also by a user who may read all.
#[cfg(unix)]
#[test]
fn what_cannot_be_looked_at_is_told_so_and_is_not_gone() {
    let home = Home::new();
    let folder = home.host().join("locked");
    std::os::unix::fs::symlink(&folder, &folder).unwrap();
    home.write(
        WOOD,
        &format!("{NOTE}The [plan](HOST/locked/plan.txt).\n"),
        "2031-02-03",
    );
    let brain = home.open();
    let signs = brain.signs().unwrap();
    assert!(signs.all.is_empty(), "{:?}", signs.all);
    let [unseen] = signs.unseen.as_slice() else {
        panic!("{:?}", signs.unseen);
    };
    assert!(
        unseen.starts_with("boats/wood.md:6 links ") && unseen.contains("could not be looked at")
    );
    let warned = brain.check(None).unwrap().warnings;
    let is_told = |text: &str| text.contains("plan.txt, which could not be looked at");
    assert!(warned.iter().any(|it| is_told(&it.text)), "{warned:?}");
}

fn found(brain: &Brain) -> Vec<Sign> {
    brain.signs().unwrap().all
}

/// Where each sign is and what it points at, that folder being `HOST`.
fn told(home: &Home, signs: &[Sign]) -> Vec<String> {
    let host = home.host().display().to_string();
    (signs.iter())
        .map(|sign| format!("{}:{} {}", sign.page.path, sign.line, sign.target))
        .map(|sign| sign.replace(&host, "HOST"))
        .collect()
}

/// The desk's record of an ask, each round answered on its day.
fn ask(days: &[&str]) -> String {
    let mut text = "---\nkind: note\norigin: desk\n---\n\n# AB12: Which wood\n".to_owned();
    for (at, day) in days.iter().enumerate().rev() {
        let round = at + 1;
        text += &format!(
            "\n## Round {round}: Which wood\n\nAsked 2031-02-01 by hull-lead (grill); answered \
             {day}.\n\n**Question:** Which?\n"
        );
    }
    text
}

const NOTE: &str = "---\nkind: note\n---\n# Wood\n\n";

#[test]
fn what_is_gone_is_a_sign_where_a_page_says_how_things_are() {
    let home = Home::new();
    let links = "The [plan](HOST/plan.txt#L3) and its [line](HOST/plan.txt:12).\n\
                 The [old plan](HOST/old%20plan.txt:12), [[tar]] and [[wood]].\n\
                 A [log](HOST/scratch/a.log).\n\n```\n[[code]]\n\n```\nAlso `[[inline]]`.\n\n\
                 See [the rig](rig.md).\n\n\
                 | a |\n|---|\n| [[wood\\|the wood]] |\n| [[hemp\\|the hemp]] |\n";
    let text = format!("{NOTE}{links}");
    home.write(WOOD, &text, "2031-02-03");
    home.write("inbox/new.md", &text, "2031-02-03");
    let log = text.replace("kind: note", "kind: log");
    home.write("boats/log.md", &log, "2031-02-03");
    let brain = home.open();

    let signs = found(&brain);
    assert_eq!(
        told(&home, &signs),
        [
            "boats/wood.md:7 HOST/old plan.txt",
            "boats/wood.md:7 tar",
            "boats/wood.md:16 rig",
            "boats/wood.md:21 hemp",
        ]
    );
    assert!(signs.iter().all(|sign| sign.kind == SignKind::Gone));
    assert_eq!(signs[1].since.as_deref(), Some("2031-02-03"));
    assert!(signs[1].text.starts_with("The [old plan]("));
    assert!(signs[1].why.contains("the page tar, which is not there"));

    // What comes back is no sign any more, though the page is as it was.
    fs::write(home.host().join("old plan.txt"), "").unwrap();
    home.write("boats/tar.md", "# Tar\n", "2031-02-04");
    assert_eq!(
        told(&home, &found(&brain)),
        ["boats/wood.md:16 rig", "boats/wood.md:21 hemp"]
    );
}

#[test]
fn an_ask_answered_again_after_the_line_was_written_is_a_sign() {
    let home = Home::new();
    home.write("desk/ab12.md", &ask(&["2031-02-04"]), "2031-02-04");
    let text = format!("{NOTE}Oak, as [[ab12]] says.\n");
    home.write(WOOD, &text, "2031-02-05");
    let brain = home.open();
    assert!(found(&brain).is_empty(), "one round only");

    let days = ["2031-02-04", "2031-02-07", "2031-02-09"];
    home.write("desk/ab12.md", &ask(&days), "2031-02-09");
    // A page written once all was known, and a line that no commit has.
    home.write("boats/hull.md", &text, "2031-02-10");
    home.put(WOOD, &format!("{text}\nPine, says [[ab12]].\n"));

    let signs = found(&brain);
    assert_eq!(told(&home, &signs), ["boats/wood.md:6 ab12"]);
    assert_eq!(signs[0].kind, SignKind::NewerRound);
    // The first answer that the line could not know.
    assert_eq!(signs[0].since.as_deref(), Some("2031-02-07"));
    assert!(
        signs[0].why.contains("round 3 on 2031-02-09"),
        "{}",
        signs[0].why
    );

    // Once the page tells of the last answer, what it said before is past.
    let text = format!("{text}\nLarch, says [[ab12]] now.\n");
    home.write(WOOD, &text, "2031-02-11");
    assert!(found(&brain).is_empty());
}

#[test]
fn a_sign_is_a_new_one_only_when_its_paragraph_or_what_it_points_at_changes() {
    let home = Home::new();
    let days = ["2031-02-04", "2031-02-07"];
    home.write("desk/ab12.md", &ask(&days), "2031-02-07");
    let text = format!("{NOTE}- Oak, as [[ab12]] says,\n  not [[tar]] nor [[pitch]].\n- Pine.\n");
    home.write(WOOD, &text, "2031-02-05");
    let brain = home.open();
    let ids = || -> Vec<(String, String)> {
        let signs = found(&brain).into_iter();
        signs.map(|sign| (sign.target, sign.id)).collect()
    };
    let was = ids();
    let targets: Vec<&str> = was.iter().map(|(target, _)| target.as_str()).collect();
    assert_eq!(targets, ["ab12", "pitch", "tar"]);
    assert!(was[1].1 != was[2].1, "two in one paragraph are told apart");

    // Edits elsewhere, also right above it, move it and change nothing.
    let moved = text
        .replace("- Oak", "- Ash.\n- Oak")
        .replace("Pine", "Elm");
    home.write(WOOD, &moved, "2031-02-11");
    assert_eq!(ids(), was);

    // Nor do other line breaks, also in a link, and other spaces.
    let broken = moved.replace(
        "as [[ab12]] says,\n  not [[tar]]",
        "as\n    [[ab12]]  says, not\n  [[tar]]",
    );
    home.put(WOOD, &broken);
    // No commit has it so, and what is not dated is behind no answer.
    assert_eq!(ids(), was[1..]);
    home.put(WOOD, &moved);

    let days = [&days[..], &["2031-02-12"]].concat();
    home.write("desk/ab12.md", &ask(&days), "2031-02-12");
    let now = ids();
    assert!(now[0].1 != was[0].1, "answered once more");
    assert_eq!(now[1..], was[1..]);

    home.write(WOOD, &moved.replace("nor", "and not"), "2031-02-13");
    let now = ids();
    assert!((now.iter()).all(|(_, id)| was.iter().all(|(_, old)| old != id)));
}
