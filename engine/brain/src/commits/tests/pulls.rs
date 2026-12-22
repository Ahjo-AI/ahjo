//! Pulls paused at each of their steps: while others commit, and to be
//! killed there. What was acknowledged, staged and edited is kept in a ledger
//! of the test's own, and afterwards all of it is accounted for.

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::process::{Child, Stdio};

use super::remote::{Pair, until};
use super::*;

/// Where a pull is paused, as Git itself comes to it.
const PAUSES: &[&str] = &["at fetch", "fetched", "at the index", "at the ref"];

/// How `git pull` is run past the brain, beside `brain pull`.
const RAW: &[&[&str]] = &[
    &["pull", "-q", "--no-rebase", "--no-edit"],
    &["pull", "-q", "--rebase"],
];

/// Has the next Git that comes to `point` wait there for [`Pause::go`].
struct Pause(PathBuf);

impl Pause {
    fn at(home: &Repository, point: &str) -> Pause {
        let dir = home.dir.path().join("pause");
        fs::create_dir_all(&dir).unwrap();
        for old in ["go", "paused"] {
            let _ = fs::remove_file(dir.join(old));
        }
        let waits = format!(
            "cd '{}' && mv armed paused 2>/dev/null || exit 0\ni=0\n\
             while [ ! -e go ] && [ $i -lt 3000 ]; do sleep 0.02; i=$((i+1)); done\nexit 0\n",
            dir.display()
        );
        let (name, state, of) = match point {
            "at fetch" => ("reference-transaction", "prepared", "refs/remotes/"),
            "fetched" => ("reference-transaction", "committed", "refs/remotes/"),
            "at the ref" => ("reference-transaction", "prepared", "refs/heads/main"),
            _ => ("post-index-change", "", ""),
        };
        let when = match name {
            "post-index-change" => String::new(),
            _ => format!(
                "seen=$(cat)\n[ \"$1\" = {state} ] || exit 0\n\
                 case \"$seen\" in *\" {of}\"*) ;; *) exit 0;; esac\n"
            ),
        };
        let hook = home.top().join(".git/hooks").join(name);
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, format!("#!/bin/sh\n{when}{waits}")).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(dir.join("armed"), "").unwrap();
        Pause(dir)
    }

    fn is_met(&self) -> bool {
        self.0.join("paused").exists()
    }

    fn go(&self) {
        fs::write(self.0.join("go"), "").unwrap();
    }
}

/// What must still be there whatever happened.
struct Ledger {
    /// The page each acknowledged commit wrote, its words and the hash.
    commits: Vec<(String, String, String)>,
    /// A staged entry that is nobody's commit: its line in the index.
    staged: Option<String>,
    /// A page that is edited and not committed.
    edited: (String, String),
}

impl Ledger {
    /// With work of others in the brain: a page that is edited, and one that
    /// is staged where what is tested begins beside it. A merge does not, and
    /// a rebase begins only beside pages that Git does not know.
    fn new(pair: &Pair, edited: &str, is_staged: bool) -> Ledger {
        pair.home.write(edited, "an edit");
        let staged = is_staged.then(|| {
            pair.home.write("staged", "staged");
            pair.home.git(&["add", "staged.md"]);
            pair.home.git(&["ls-files", "--stage", "staged.md"])
        });
        Ledger {
            commits: Vec::new(),
            staged,
            edited: (edited.to_owned(), Repository::text("an edit")),
        }
    }

    #[track_caller]
    fn holds(&self, home: &Repository, are_hashes_kept: bool, when: &str) {
        for (page, words, hash) in &self.commits {
            if are_hashes_kept {
                let (is_in, said) = home.try_git(&["merge-base", "--is-ancestor", hash, "HEAD"]);
                assert!(
                    is_in,
                    "{when}: the commit of {page} is not in history {said}"
                );
            }
            let file = format!("{page}.md");
            let all = home.git(&["log", "--format=%H", "HEAD", "--", &file]);
            let is_there = (all.lines()).any(|commit| {
                home.try_git(&["show", &format!("{commit}:{file}")])
                    == (true, Repository::text(words).trim_end().to_owned())
            });
            assert!(is_there, "{when}: what was committed to {page} is gone");
        }
        if let Some(staged) = &self.staged {
            let now = home.git(&["ls-files", "--stage", "staged.md"]);
            assert_eq!(&now, staged, "{when}");
        }
        assert_eq!(home.read(&self.edited.0), self.edited.1, "{when}");
    }
}

/// A process of its own that runs `does`, in a group of its own with the Git
/// it starts.
fn process(home: &Repository, does: &str) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args([
            "commits::tests::a_process_that_dies",
            "--exact",
            "--ignored",
        ])
        .env("BRAIN_DOES", does)
        .env("BRAIN_PAGES", home.pages())
        .env("BRAIN_INDEX", home.dir.path().join("index-of-dead"))
        .env("BRAIN_SAYS", home.dir.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap()
}

/// What such a process does: commits a page as a server does, saying first
/// that it asks, and then the hash.
pub fn commit(pages: &Path, page: &str) {
    let says = PathBuf::from(std::env::var_os("BRAIN_SAYS").unwrap());
    fs::write(says.join(format!("{page}.asks")), "").unwrap();
    let paths = [format!("{page}.md")];
    let mut turn = Turn::take(pages, Instant::now() + Duration::from_secs(90)).unwrap();
    turn.copy(&paths).unwrap();
    let made = turn.commit("a change", &paths).unwrap().unwrap();
    fs::write(says.join(format!("{page}.made")), made.commit).unwrap();
}

/// The hash of a commit of `words` to the page. It waits for its turn, which a
/// Git that outlives a killed server holds, and then shortly for the rest.
fn commit_page(home: &Repository, words: &str) -> Result<String, ahjo_core::Error> {
    home.write("page", words);
    let paths = ["page.md".to_owned()];
    let mut turn = Turn::take(&home.pages(), patient())?;
    turn.deadline = Instant::now() + Duration::from_secs(1);
    turn.copy(&paths)?;
    Ok(turn.commit("a change", &paths)?.unwrap().commit)
}

/// A pair whose other clone has pushed; and here a commit that it lacks, if
/// `is_ahead`, so that the pull makes a merge.
fn parted(is_ahead: bool) -> Pair {
    let mut pair = Pair::new();
    pair.other_pushes();
    if is_ahead {
        pair.home.write("fourth", "ours");
        pair.home.git(&["commit", "-q", "-a", "-m", "ours"]);
    }
    pair
}

#[test]
fn ten_processes_wait_for_a_pull_and_none_falls_inside_it() {
    std::thread::scope(|all| {
        for point in PAUSES {
            for is_ahead in [false, true] {
                all.spawn(move || ten_wait(point, is_ahead));
            }
        }
    });
}

fn ten_wait(point: &str, is_ahead: bool) {
    let pair = parted(is_ahead);
    let home = &pair.home;
    let mut ledger = Ledger::new(&pair, "third", !is_ahead);
    let names: Vec<String> = (0..10).map(|n| format!("own{n}")).collect();
    for name in &names {
        home.write(name, name);
    }
    let before = home.git(&["rev-parse", "HEAD"]);
    // Read now: once pulled, the server pushes some of the ten too.
    let theirs = pair.of_remote();
    let brain = home.brain();
    let pause = Pause::at(home, point);
    let says = home.dir.path();
    std::thread::scope(|all| {
        let pull = all.spawn(|| brain.pull());
        until("the pull is paused", || pause.is_met());
        let asking: Vec<Child> = (names.iter())
            .map(|name| process(home, &format!("own {name}")))
            .collect();
        until("all ten ask", || {
            (names.iter()).all(|name| says.join(format!("{name}.asks")).exists())
        });
        // Long enough for one that did not wait: a commit takes a tenth.
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(home.git(&["rev-parse", "HEAD"]), before, "{point}");
        for name in &names {
            let made = says.join(format!("{name}.made"));
            assert!(!made.exists(), "{point}: {name} fell inside the pull");
        }
        pause.go();
        pull.join().unwrap().unwrap();
        for mut asking in asking {
            assert!(asking.wait().unwrap().success(), "{point}");
        }
    });
    for name in names {
        let hash = fs::read_to_string(says.join(format!("{name}.made"))).unwrap();
        ledger.commits.push((name.clone(), name, hash));
    }
    ledger.holds(home, true, point);
    home.is_whole();
    // The pull's own commit comes before all ten.
    let order = home.git(&["rev-list", "--first-parent", "HEAD"]);
    let pulled = 10 + usize::from(is_ahead);
    assert!(order.lines().count() >= pulled, "{point}");
    home.git(&["merge-base", "--is-ancestor", &theirs, "HEAD~10"]);
}

#[test]
fn a_pull_killed_at_any_step_leaves_what_git_and_the_server_understand() {
    std::thread::scope(|all| {
        for point in PAUSES {
            for is_ahead in [false, true] {
                // The server alone, whose Git goes on, and all of it.
                for is_git_too in [false, true] {
                    all.spawn(move || killed(point, is_ahead, is_git_too));
                }
            }
        }
    });
}

fn killed(point: &str, is_ahead: bool, is_git_too: bool) {
    let when = format!("{point}, ahead {is_ahead}, git too {is_git_too}");
    let pair = parted(is_ahead);
    let home = &pair.home;
    let mut ledger = Ledger::new(&pair, "third", !is_ahead);
    let pause = Pause::at(home, point);
    let mut server = process(home, "pull");
    until("the pull is paused", || pause.is_met());
    let group = i32::try_from(server.id()).unwrap();
    if is_git_too {
        // SAFETY: kill takes no memory; the group is the process's own.
        assert_eq!(unsafe { libc::kill(-group, libc::SIGKILL) }, 0);
    } else {
        server.kill().unwrap();
    }
    server.wait().unwrap();
    pause.go();

    home.git(&["status"]);
    let commits = |words: &str| commit_page(home, words);
    match commits("after") {
        Ok(hash) => ledger
            .commits
            .push(("page".to_owned(), "after".to_owned(), hash)),
        Err(error) => {
            assert_eq!(error.code, "git_busy", "{when}: {error}");
            assert!(
                ["is under way", ".lock"]
                    .iter()
                    .any(|what| error.message.contains(what)),
                "{when}: {error}"
            );
        }
    }
    ledger.holds(home, true, &when);

    // Beside a Git that still goes on, fsck may read a ref to what it did not
    // see yet.
    until("no Git of the pull is left", || {
        // SAFETY: signal 0 only asks whether the group has a process.
        let asked = unsafe { libc::kill(-group, 0) };
        asked != 0
    });
    home.git(&["fsck", "--strict", "--no-dangling"]);

    // What Git's own words tell a person to do, and then all goes on.
    for lock in ["index.lock", "HEAD.lock", "refs/heads/main.lock"] {
        let _ = fs::remove_file(home.top().join(".git").join(lock));
    }
    let _ = fs::remove_file(home.top().join(".git/refs/remotes/origin/main.lock"));
    if home.top().join(".git/MERGE_HEAD").exists() {
        home.git(&["commit", "-q", "--no-edit"]);
        ledger.staged = None;
    }
    let hash = commits("at last").unwrap_or_else(|error| panic!("{when}: {error}"));
    ledger
        .commits
        .push(("page".to_owned(), "at last".to_owned(), hash));
    ledger.holds(home, true, &when);
    let brain = home.brain();
    if let Err(error) = brain.pull() {
        assert_eq!(error.code, "pull_refused", "{when}: {error}");
        assert!(error.message.contains("nothing staged"), "{when}: {error}");
        home.git(&["commit", "-q", "-m", "staged"]);
        ledger.staged = None;
        brain.pull().unwrap();
    }
    assert!(home.pages().join("theirs1.md").exists(), "{when}");
    ledger.holds(home, true, &when);
    home.is_whole();
}

#[test]
fn a_pull_past_the_brain_may_be_raced_by_commits_at_any_step() {
    std::thread::scope(|all| {
        for raw in RAW {
            for point in PAUSES {
                for is_ahead in [false, true] {
                    all.spawn(move || raced(raw, point, is_ahead));
                }
            }
        }
    });
}

fn raced(raw: &[&str], point: &str, is_ahead: bool) {
    let is_rebase = raw.contains(&"--rebase");
    let when = format!("{raw:?} {point}, ahead {is_ahead}");
    let pair = parted(is_ahead);
    let home = &pair.home;
    let edited = if is_rebase { "untracked" } else { "third" };
    let mut ledger = Ledger::new(&pair, edited, !is_rebase && !is_ahead);
    if is_ahead {
        let hash = home.git(&["rev-parse", "HEAD"]);
        ledger.commits.push(("fourth".into(), "ours".into(), hash));
    }
    let pause = Pause::at(home, point);
    let mut commits = |words: &str| match commit_page(home, words) {
        Ok(hash) => ledger.commits.push(("page".into(), words.into(), hash)),
        Err(error) => {
            assert_eq!(error.code, "git_busy", "{when}: {error}");
            home.git(&["restore", "--source=HEAD", "page.md"]);
        }
    };
    let (is_pulled, said) = std::thread::scope(|all| {
        let pull = all.spawn(|| home.try_git(raw));
        until("the pull is paused", || {
            pause.is_met() || pull.is_finished()
        });
        assert!(pause.is_met(), "{when} was not met: {:?}", pull.join());
        commits("while it was paused");
        pause.go();
        pull.join().unwrap()
    });
    // Where it could not finish, it said so.
    assert!(is_pulled || !said.is_empty(), "{when}");
    ledger.holds(home, !is_rebase, &when);
    home.is_whole();

    // The index goes by what is in the folder now.
    let brain = home.brain();
    let shown = brain.show("page").unwrap();
    assert_eq!(shown.text, home.read("page"), "{when}");
    if is_pulled {
        assert!(brain.show("theirs1").is_ok(), "{when}");
        brain.pull().unwrap();
        assert_eq!(brain.unpushed(), None, "{when}");
        ledger.holds(home, !is_rebase, &when);
    }
}

/// Git refuses a merge beside something staged, and to do so it takes all
/// work out of the folder and puts it back. A commit in that moment, by
/// whatever program, makes it leave the work out. What was committed stands,
/// and what was staged and edited is still in Git's store. An older Git (2.34)
/// refuses at once and touches nothing.
#[test]
fn a_refused_pull_past_the_brain_leaves_all_in_gits_store() {
    let pair = parted(true);
    let home = &pair.home;
    let before = Ledger::new(&pair, "third", true);
    let blobs = [("staged", "staged"), ("third", "an edit")].map(|(page, words)| {
        assert_eq!(home.read(page), Repository::text(words));
        home.git(&["hash-object", &format!("{page}.md")])
    });
    let pause = Pause::at(home, "at the index");
    let (hash, is_at_once) = std::thread::scope(|all| {
        let pull = all.spawn(|| home.try_git(RAW[0]));
        until("the pull is paused", || {
            pause.is_met() || pull.is_finished()
        });
        let is_at_once = !pause.is_met();
        if is_at_once {
            pause.go();
        }
        let hash = commit_page(home, "while it was paused").unwrap();
        pause.go();
        let (is_pulled, said) = pull.join().unwrap();
        assert!(!is_pulled && said.contains("staged.md"), "{said}");
        (hash, is_at_once)
    });
    home.git(&["merge-base", "--is-ancestor", &hash, "HEAD"]);
    match is_at_once {
        true => before.holds(home, true, "refused at once"),
        false => {
            for blob in blobs {
                home.git(&["cat-file", "-e", &blob]);
            }
        }
    }

    // brain pull refuses before Git comes to that.
    let pair = parted(true);
    let home = &pair.home;
    let before = Ledger::new(&pair, "third", true);
    let head = home.git(&["rev-parse", "HEAD"]);
    let refused = home.brain().pull().unwrap_err();
    assert_eq!(refused.code, "pull_refused");
    assert!(
        refused
            .message
            .contains("nothing staged; commit or unstage: staged.md")
    );
    before.holds(home, true, "refused");
    assert_eq!(home.git(&["stash", "list"]), "");
    assert_eq!(home.git(&["rev-parse", "HEAD"]), head);
}
