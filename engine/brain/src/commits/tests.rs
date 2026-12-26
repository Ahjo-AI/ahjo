//! Commits interrupted at every step, and raced by other programs. A process
//! of its own is killed, and what it left is read with Git alone.

#[cfg(unix)]
mod pulls;
#[cfg(unix)]
mod remote;
mod writes;

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use super::{Turn, settle};
use crate::{Brain, Committed, Message, Places};

type Watch = Box<dyn FnMut(&str)>;

thread_local! {
    /// What a test does when its commit comes to a point.
    static WATCH: RefCell<Option<Watch>> = const { RefCell::new(None) };
}

pub fn at(point: &str) {
    if std::env::var("BRAIN_DIES_AT").is_ok_and(|dies| dies == point) {
        die_now();
    }
    // Taken meanwhile: what it does may come to a point too.
    if let Some(mut watch) = WATCH.take() {
        watch(point);
        WATCH.set(Some(watch));
    }
}

/// Ends this process where it stands, as a kill does. Not an abort: that
/// hands a dump of the whole process to the system's crash handler, thousands
/// of times over (ahjo-azjq).
fn die_now() -> ! {
    #[cfg(unix)]
    // SAFETY: a signal to this very process, which nothing here outlives.
    unsafe {
        libc::kill(libc::getpid(), libc::SIGKILL);
    }
    std::process::abort()
}

/// Runs `then` the first time the commit is at `point`.
fn when(point: &'static str, then: impl FnOnce() + 'static) {
    let mut then = Some(then);
    WATCH.set(Some(Box::new(move |now| {
        if now == point
            && let Some(then) = then.take()
        {
            then();
        }
    })));
}

/// Every point between two steps, in order.
const POINTS: &[&str] = &[
    "copied",
    "checked",
    "journaled",
    "linked",
    "built",
    "noted",
    "moved",
    "indexed",
    "released",
    "done",
];
/// Those that settling an interrupted commit comes to.
const SETTLING: &[&str] = &["indexed", "released", "done"];

/// The pages that [`at_work`] leaves to commit.
const OWN: &[&str] = &["page", "gone", "new"];

/// A folder in memory, where the system has room for one and runs hooks in
/// it: every step of a commit syncs, which on a disk is most of a test's time,
/// and a killed process, unlike a machine, loses nothing for want of it.
fn in_memory() -> Option<tempfile::TempDir> {
    #[cfg(target_os = "linux")]
    {
        let memory = "/dev/shm";
        let is = rustix::fs::statvfs(memory).ok()?;
        let has_room = is.f_bavail.saturating_mul(is.f_frsize) >= 1 << 30;
        let runs = !is.f_flag.contains(rustix::fs::StatVfsMountFlags::NOEXEC);
        if has_room && runs {
            let mut named = tempfile::Builder::new();
            return named.prefix("ahjo-brain-test-").tempdir_in(memory).ok();
        }
    }
    None
}

struct Repository {
    dir: tempfile::TempDir,
    /// The brain's folder in it.
    sub: &'static str,
}

impl Repository {
    fn new(sub: &'static str) -> Repository {
        let dir = in_memory().unwrap_or_else(|| tempfile::tempdir().unwrap());
        let home = Repository { dir, sub };
        fs::create_dir_all(home.pages()).unwrap();
        home.git(&["init", "-q", "-b", "main", home.top().to_str().unwrap()]);
        home.git(&["config", "user.name", "Robin"]);
        home.git(&["config", "user.email", "robin@example.invalid"]);
        home.git(&["config", "commit.gpgSign", "false"]);
        for page in ["page", "other", "third", "fourth"] {
            home.write(page, "one");
        }
        home.git(&["add", "-A"]);
        home.git(&["commit", "-q", "-m", "first"]);
        home
    }

    fn top(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    fn pages(&self) -> PathBuf {
        self.top().join(self.sub)
    }

    fn places(&self) -> Places {
        Places {
            pages: self.pages(),
            sources: self.dir.path().join("sources"),
            index: self.dir.path().join("index"),
            model: None,
            policy: String::new(),
        }
    }

    fn text(words: &str) -> String {
        format!("# Page\n\n{words}\n")
    }

    fn write(&self, page: &str, words: &str) {
        fs::write(self.pages().join(format!("{page}.md")), Self::text(words)).unwrap();
    }

    fn read(&self, page: &str) -> String {
        fs::read_to_string(self.pages().join(format!("{page}.md"))).unwrap()
    }

    /// Git in the brain's folder, and whether it went well.
    fn try_git(&self, args: &[&str]) -> (bool, String) {
        let mut git = super::git::git(&self.pages());
        let done = (git.args(args))
            .env_remove("GIT_LITERAL_PATHSPECS")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.dir.path().join("none"))
            .env("GIT_EDITOR", "true")
            .output()
            .unwrap();
        let said = [done.stdout, done.stderr].concat();
        (
            done.status.success(),
            String::from_utf8_lossy(&said).trim_end().to_owned(),
        )
    }

    #[track_caller]
    fn git(&self, args: &[&str]) -> String {
        let (is_done, said) = self.try_git(args);
        assert!(is_done, "git {args:?}: {said}");
        said
    }

    /// Commits, settles or starts, as `does` says, in a process of its own
    /// that dies at `point`, and whether it came to that.
    fn die(&self, point: &str, does: &str) -> bool {
        let died = Command::new(std::env::current_exe().unwrap())
            .args([
                "commits::tests::a_process_that_dies",
                "--exact",
                "--ignored",
            ])
            .env("BRAIN_DIES_AT", point)
            .env("BRAIN_DOES", does)
            .env("BRAIN_PAGES", self.pages())
            .env("BRAIN_INDEX", self.dir.path().join("index-of-dead"))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&died.stderr);
        assert!(!said.contains("panicked"), "{point}: {said}");
        !died.status.success()
    }

    /// What Git's index holds of every file but the commit's own: its mode,
    /// hash and stage.
    fn staged(&self) -> Vec<String> {
        let all = self.git(&["ls-files", "--stage"]);
        (all.lines())
            .filter(|line| !OWN.iter().any(|page| line.ends_with(&format!("{page}.md"))))
            .map(str::to_owned)
            .collect()
    }

    fn lock(&self) -> PathBuf {
        self.top().join(".git/index.lock")
    }

    /// What `git status` says, a line each.
    fn status(&self) -> Vec<String> {
        let said = self.git(&["status", "--porcelain"]);
        said.lines().map(str::to_owned).collect()
    }

    /// The words of `page` in HEAD.
    fn of_head(&self, page: &str) -> String {
        self.git(&["show", &format!("HEAD:./{page}.md")])
    }

    /// Git finds nothing wrong. One from 2.48 to 2.54 takes the lock that a
    /// killed Git left beside a ref for a ref with bad content; that alone
    /// is passed over, as later ones do.
    #[track_caller]
    fn is_sound(&self) {
        let (is_done, said) = self.try_git(&["fsck", "--strict", "--no-dangling"]);
        let is_of_lock =
            |line: &str| line.starts_with("error: refs/") && line.contains(".lock: badRefContent:");
        let is_only_locks = !said.is_empty() && said.lines().all(is_of_lock);
        assert!(is_done || is_only_locks, "git fsck: {said}");
    }

    #[track_caller]
    fn is_whole(&self) {
        self.is_sound();
        assert!(!self.lock().exists(), "index.lock was left");
        let left: Vec<_> = fs::read_dir(self.top().join(".git/ahjo-brain"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.file_name().into_string().unwrap())
            .filter(|name| name.starts_with("scratch"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    fn brain(&self) -> Brain {
        Brain::open(&self.places()).unwrap()
    }

    /// Commits `pages` with a short patience.
    fn commit(&self, pages: &[&str]) -> Result<Committed, ahjo_core::Error> {
        let paths: Vec<String> = pages.iter().map(|page| format!("{page}.md")).collect();
        self.brain().commit("a change", Some(&paths))
    }
}

/// For what must come to its end, however slow the machine: as long as a
/// commit of the product waits. A Git that another thread is just starting
/// can hold the lock a moment longer.
fn patient() -> Instant {
    Instant::now() + crate::WAIT
}

/// For what waits its time out.
fn soon() -> Instant {
    Instant::now() + Duration::from_millis(100)
}

/// Not a test: what [`Repository::die`] runs.
#[test]
#[ignore = "run by the others, to be killed"]
fn a_process_that_dies() {
    let Some(pages) = std::env::var_os("BRAIN_PAGES").map(PathBuf::from) else {
        return;
    };
    let does = std::env::var("BRAIN_DOES").unwrap();
    if does == "settle" {
        let _ = settle(&pages, patient());
        return;
    }
    #[cfg(unix)]
    if let Some(page) = does.strip_prefix("own ") {
        return pulls::commit(&pages, page);
    }
    let brain = Brain::open(&Places {
        sources: pages.join("none"),
        index: std::env::var_os("BRAIN_INDEX").unwrap().into(),
        pages,
        model: None,
        policy: String::new(),
    });
    if let Some(does) = does.strip_prefix("write ") {
        let _ = writes::run(&brain.unwrap(), does);
    } else if does == "commit" {
        let paths: Vec<String> = OWN.iter().map(|page| format!("{page}.md")).collect();
        let _ = brain.unwrap().commit("a change", Some(&paths));
    } else if does == "pull" {
        let _ = brain.unwrap().pull();
    } else if does == "push" || does == "push none" {
        let brain = brain.unwrap();
        let message = Message {
            is_trial: false,
            text: "a change",
            is_local: does == "push none",
        };
        (brain.commit(message, Some(&["page.md".into()]))).unwrap();
        brain.remote.push_now();
    }
}

/// What is there before a commit is interrupted: the commit's own files, and
/// others' work, staged and not.
fn at_work(sub: &'static str) -> Repository {
    let home = Repository::new(sub);
    home.write("gone", "to delete");
    home.git(&["add", "gone.md"]);
    home.git(&["commit", "-q", "-m", "second"]);
    home.write("page", "two");
    home.write("new", "a new one");
    fs::remove_file(home.pages().join("gone.md")).unwrap();
    home.write("other", "staged");
    home.git(&["add", "other.md"]);
    home.write("other", "edited since");
    home.write("third", "edited");
    home
}

/// What others staged, as Git has it, and what they wrote.
#[track_caller]
fn others_are_as_they_were(home: &Repository, point: &str) {
    assert_eq!(
        home.read("other"),
        Repository::text("edited since"),
        "{point}"
    );
    assert_eq!(home.read("third"), Repository::text("edited"), "{point}");
    let staged = home.git(&["show", ":./other.md"]);
    assert_eq!(staged, "# Page\n\nstaged", "{point}");
}

#[test]
fn killed_at_any_step_a_commit_is_whole_or_not_there() {
    for sub in ["", "notes"] {
        for point in POINTS {
            let home = at_work(sub);
            let before = home.git(&["rev-parse", "HEAD"]);
            let staged = home.staged();
            assert!(home.die(point, "commit"), "{point}");
            let is_held = ["linked", "built", "noted", "moved", "indexed"].contains(point);
            assert_eq!(home.lock().exists(), is_held, "{point}");
            // While it is held, a commit that would undo this one is refused.
            if is_held {
                assert!(!home.try_git(&["commit", "-q", "-m", "mine"]).0, "{point}");
            }

            settle(&home.pages(), patient()).unwrap();
            home.is_whole();
            assert_eq!(home.staged(), staged, "{point}");
            others_are_as_they_were(&home, point);
            let is_made = ["moved", "indexed", "released", "done"].contains(point);
            let status = home.status();
            let (head, own) = (home.git(&["rev-parse", "HEAD"]), status.len());
            assert_eq!(is_made, head != before, "{point}");
            if is_made {
                assert_eq!(home.git(&["rev-parse", "HEAD~"]), before, "{point}");
                assert_eq!(home.of_head("page"), "# Page\n\ntwo", "{point}");
                assert_eq!(own, 2, "{point}: {status:?}");
            } else {
                assert_eq!(own, 5, "{point}: {status:?}");
                let done = home.commit(&["page", "gone", "new"]).unwrap();
                assert_eq!(done.files, ["gone.md", "new.md", "page.md"], "{point}");
            }
            // A plain commit now holds what was staged, and undoes nothing.
            home.git(&["commit", "-q", "-m", "mine"]);
            let names = home.git(&["show", "--name-only", "--format=", "--relative"]);
            assert_eq!(names, "other.md", "{point}");
            assert_eq!(home.of_head("page"), "# Page\n\ntwo", "{point}");
            assert!(!home.try_git(&["show", "HEAD:./gone.md"]).0, "{point}");
            assert_eq!(home.status().len(), 2, "{point}");
        }
    }
}

#[test]
fn settling_may_be_killed_too_with_people_at_work_between() {
    std::thread::scope(|all| {
        for first in POINTS {
            all.spawn(move || {
                for second in SETTLING {
                    for third in SETTLING {
                        settled_after([*first, *second, *third]);
                    }
                }
            });
        }
    });
}

fn settled_after(points: [&str; 3]) {
    let home = at_work("");
    let at = points.join(", ");
    assert!(home.die(points[0], "commit"), "{at}");
    // What Git acknowledged: its commits, and what it staged since.
    let (mut commits, mut staged) = (vec![home.git(&["rev-parse", "HEAD"])], home.staged());
    for (turn, does) in ["settle", "start"].into_iter().enumerate() {
        // Between, a page is edited, another staged and a commit tried.
        let page = format!("extra{turn}");
        home.write(&page, &at);
        if home.try_git(&["add", &format!("{page}.md")]).0 {
            let hash = home.git(&["hash-object", &format!("{page}.md")]);
            staged.push(format!("100644 {hash} 0\t{page}.md"));
        }
        if home.try_git(&["commit", "-q", "-m", "mine"]).0 {
            commits.push(home.git(&["rev-parse", "HEAD"]));
        }
        home.die(points[turn + 1], does);
    }
    settle(&home.pages(), patient()).unwrap_or_else(|error| panic!("{at}: {error}"));
    let mut is_all_there = |commits: &[String]| {
        home.is_whole();
        others_are_as_they_were(&home, &at);
        staged.sort_by(|a, b| a.split('\t').next_back().cmp(&b.split('\t').next_back()));
        assert_eq!(home.staged(), staged, "{at}");
        for commit in commits {
            home.git(&["merge-base", "--is-ancestor", commit, "HEAD"]);
        }
        for turn in 0..2 {
            assert_eq!(home.read(&format!("extra{turn}")), Repository::text(&at));
        }
    };
    is_all_there(&commits);
    if home.try_git(&["show", "HEAD:./gone.md"]).0 {
        commits.extend(home.commit(OWN).unwrap().commit);
    }
    home.git(&["commit", "-q", "--allow-empty", "-m", "mine"]);
    is_all_there(&commits);
    assert_eq!(home.of_head("page"), "# Page\n\ntwo", "{at}");
    assert_eq!(home.of_head("new"), "# Page\n\na new one", "{at}");
    assert!(!home.try_git(&["show", "HEAD:./gone.md"]).0, "{at}");
}

/// Killed once HEAD had moved, after which a person deleted `index.lock`: the
/// index may be behind by accident or on purpose.
#[test]
fn what_is_not_clear_is_told_and_left() {
    let home = at_work("");
    home.die("moved", "commit");
    fs::remove_file(home.lock()).unwrap();
    let staged = home.git(&["diff", "--cached"]);
    for _ in 0..2 {
        let error = settle(&home.pages(), soon()).unwrap_err();
        assert_eq!(error.code, "commit_unclear");
        assert!(
            error
                .message
                .contains("restore --staged -- gone.md new.md page.md")
        );
        assert_eq!(home.commit(&["third"]).unwrap_err().code, "commit_unclear");
        assert_eq!(home.git(&["diff", "--cached"]), staged);
        assert!(!home.lock().exists());
    }
    // What it says to do is enough.
    home.git(&["restore", "--staged", "--", "gone.md", "new.md", "page.md"]);
    assert_eq!(home.commit(&["third"]).unwrap().files, ["third.md"]);
    assert_eq!(home.of_head("page"), "# Page\n\ntwo");
    home.is_whole();

    // Nor is the index its own once a person has written over it.
    let home = at_work("");
    home.die("noted", "commit");
    fs::remove_file(home.lock()).unwrap();
    home.git(&["commit", "-q", "-m", "mine"]);
    home.git(&["add", "page.md"]);
    fs::hard_link(home.top().join(".git/ahjo-brain/lock"), home.lock()).unwrap();
    let error = settle(&home.pages(), soon()).unwrap_err();
    assert_eq!(error.code, "commit_unclear");
    assert!(home.lock().exists());
    fs::remove_file(home.lock()).unwrap();
    settle(&home.pages(), patient()).unwrap();
    assert_eq!(home.git(&["show", ":./page.md"]), "# Page\n\ntwo");

    // A journal that does not read is nobody's to guess at.
    let journal = home.top().join(".git/ahjo-brain/journal");
    fs::write(&journal, "{").unwrap();
    assert_eq!(home.commit(&["third"]).unwrap_err().code, "commit_unclear");
    assert_eq!(fs::read_to_string(&journal).unwrap(), "{");
}

/// Killed once HEAD had moved, and HEAD then put on a commit of another's that
/// has the page too: Git's index alone is behind.
#[test]
fn a_history_written_anew_after_a_kill_is_not_taken_for_settled() {
    let home = at_work("");
    home.write("with space", "two");
    assert!(home.die("moved", "commit"));
    let made = home.git(&["commit-tree", "HEAD^{tree}", "-p", "HEAD~", "-m", "theirs"]);
    home.git(&["update-ref", "HEAD", &made]);
    for _ in 0..2 {
        assert_eq!(
            settle(&home.pages(), soon()).unwrap_err().code,
            "commit_unclear"
        );
        assert!(home.lock().exists());
    }
    fs::remove_file(home.lock()).unwrap();
    let error = settle(&home.pages(), soon()).unwrap_err();
    assert!(
        error
            .message
            .contains("restore --staged -- gone.md new.md page.md")
    );
    home.git(&["restore", "--staged", "--", "gone.md", "new.md", "page.md"]);
    settle(&home.pages(), patient()).unwrap();
    assert_eq!(
        home.status(),
        ["MM other.md", " M third.md", "?? \"with space.md\""]
    );
    assert_eq!(super::quoted("it's a page.md"), "'it'\\''s a page.md'");
}

/// Has Git run `does` once, when HEAD has moved, and then be killed.
#[cfg(unix)]
fn hook(home: &Repository, does: &str) {
    use std::os::unix::fs::PermissionsExt;
    let hook = home.top().join(".git/hooks/reference-transaction");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let once = home.dir.path().join("once");
    let once = once.display();
    let text = format!(
        "#!/bin/sh\n[ \"$1\" = committed ] && [ ! -e '{once}' ] || exit 0\ntouch '{once}'\n\
         {does}\nkill -9 $PPID\n"
    );
    fs::write(&hook, text).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn a_move_that_a_hook_calls_failed_still_counts() {
    let home = at_work("");
    // Others build on the commit before this one hears of it.
    hook(
        &home,
        "made=$(git commit-tree HEAD^{tree} -p HEAD -m theirs)\ngit update-ref HEAD $made",
    );
    let done = home.commit(OWN).unwrap();
    assert_eq!(home.git(&["rev-parse", "HEAD~"]), done.commit.unwrap());
    assert_eq!(
        home.git(&["log", "--format=%s"]),
        "theirs\na change\nsecond\nfirst"
    );
    others_are_as_they_were(&home, "hook");
    assert_eq!(home.status().len(), 2);
    home.is_whole();
}

#[cfg(unix)]
#[test]
fn a_move_nobody_can_tell_of_is_settled_once_git_can() {
    let home = at_work("");
    let head = home.top().join(".git/HEAD");
    hook(&home, &format!("echo broken > '{}'", head.display()));
    assert_eq!(home.commit(OWN).unwrap_err().code, "commit_unfinished");
    assert!(home.lock().exists());
    fs::write(head, "ref: refs/heads/main\n").unwrap();
    assert_eq!(home.commit(&["third"]).unwrap().files, ["third.md"]);
    assert_eq!(
        home.git(&["log", "--format=%s"]),
        "a change\na change\nsecond\nfirst"
    );
    assert_eq!(home.of_head("page"), "# Page\n\ntwo");
    assert_eq!(home.status(), ["MM other.md"]);
    home.is_whole();
}

#[test]
fn another_programs_lock_is_waited_for_and_never_removed() {
    let home = at_work("");
    fs::write(home.lock(), "").unwrap();
    let take = || Turn::take(&home.pages(), soon());
    let paths = ["page.md".to_owned()];
    let mut turn = take().unwrap();
    turn.copy(&paths).unwrap();
    let error = turn.commit("a change", &paths).err().unwrap();
    assert_eq!(error.code, "git_busy");
    assert!(error.message.contains("index.lock"));
    assert!(home.lock().exists());
    drop(turn);

    // One that goes in time is only waited for.
    let lock = home.lock();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        fs::remove_file(lock).unwrap();
    });
    assert_eq!(home.commit(&["page"]).unwrap().files, ["page.md"]);

    // One that appears after a crash.
    for point in ["noted", "moved", "indexed"] {
        let home = at_work("");
        home.die(point, "commit");
        fs::remove_file(home.lock()).unwrap();
        fs::write(home.lock(), "").unwrap();
        let error = settle(&home.pages(), soon()).unwrap_err();
        assert_eq!(error.code, "commit_unfinished", "{point}");
        assert_eq!(fs::read(home.lock()).unwrap(), b"");
        assert_eq!(
            Turn::take(&home.pages(), soon()).err().unwrap().code,
            error.code
        );
    }
}

#[test]
fn a_file_changed_while_it_is_checked_is_committed_as_it_was_checked() {
    for point in ["copied", "checked", "linked", "built", "moved"] {
        let home = Repository::new("");
        home.write("page", "two");
        let file = home.pages().join("page.md");
        when(point, move || {
            fs::write(file, "# Page\n\nSee [[nowhere]].\n").unwrap();
        });
        let done = home.commit(&["page"]).unwrap();
        assert!(done.commit.is_some(), "{point}");
        assert_eq!(home.of_head("page"), "# Page\n\ntwo", "{point}");
        assert_eq!(home.status(), [" M page.md"], "{point}");
        assert!(home.read("page").contains("nowhere"));
        let refused = home.commit(&["page"]).unwrap();
        assert!(refused.commit.is_none() && refused.checked.problems.len() == 1);
        home.is_whole();
    }
}

#[test]
fn a_file_that_comes_or_goes_while_it_is_checked_is_copied_again() {
    let home = Repository::new("");
    fs::remove_file(home.pages().join("page.md")).unwrap();
    let file = home.pages().join("page.md");
    when("copied", move || {
        fs::write(file, "# Page\n\nSee [[nowhere]].\n").unwrap();
    });
    let refused = home.commit(&["page"]).unwrap();
    assert_eq!(refused.checked.problems.len(), 1);

    home.write("page", "two");
    let file = home.pages().join("page.md");
    when("copied", move || fs::remove_file(file).unwrap());
    assert_eq!(home.commit(&["page"]).unwrap().files, ["page.md"]);
    assert!(!home.try_git(&["show", "HEAD:./page.md"]).0);
}

#[test]
fn rules_changed_while_they_are_checked_are_checked_again() {
    let home = Repository::new("");
    let file = home.pages().join("brain.toml");
    fs::write(&file, "summaries = false\n").unwrap();
    when("copied", move || {
        fs::write(file, "summaries = 3\n").unwrap()
    });
    let brain = home.brain();
    let refused = brain.commit("rules", Some(&["brain.toml".into()])).unwrap();
    assert!(refused.commit.is_none());
    assert!(refused.checked.problems[0].text.starts_with("brain.toml: "));
}

/// HEAD moves without Git's lock on the index when a program writes it.
#[test]
fn head_that_moves_meanwhile_is_built_on() {
    for point in ["linked", "built", "noted"] {
        let home = at_work("");
        let top = home.top();
        when(point, move || {
            let git = |args: &[&str]| {
                let mut git = super::git::git(&top);
                super::git::line(git.args(args)).unwrap()
            };
            let made = git(&["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "theirs"]);
            git(&["update-ref", "HEAD", &made]);
        });
        let done = home.commit(&["page"]).unwrap();
        assert_eq!(home.git(&["rev-parse", "HEAD"]), done.commit.unwrap());
        let log = home.git(&["log", "--format=%s"]);
        assert_eq!(log, "a change\ntheirs\nsecond\nfirst", "{point}");
        others_are_as_they_were(&home, point);
        home.is_whole();
    }
}

#[test]
fn a_page_staged_in_another_version_is_refused_and_both_are_kept() {
    let own = |home: &Repository| {
        let index = home.git(&["ls-files", "--stage"]);
        (index, home.git(&["rev-parse", "HEAD"]), home.status())
    };
    // Staged as the file, or as HEAD: nothing to lose.
    for staged in ["two", "one"] {
        let home = Repository::new("");
        home.write("page", staged);
        home.git(&["add", "page.md"]);
        home.write("page", "two");
        assert_eq!(home.commit(&["page"]).unwrap().files, ["page.md"]);
        assert!(home.status().is_empty(), "{staged}");
    }
    let refused = |home: &Repository, way_out: &str| {
        let before = own(home);
        let error = home.commit(&["page", "other"]).unwrap_err();
        assert_eq!(error.code, "staged_otherwise", "{}", error.message);
        assert!(error.message.contains(way_out), "{}", error.message);
        assert_eq!(own(home), before);
        home.is_whole();
    };

    let home = Repository::new("");
    home.write("other", "two");
    home.write("page", "staged");
    home.git(&["add", "page.md"]);
    home.write("page", "two");
    refused(&home, "git restore --staged -- page.md");
    assert_eq!(home.git(&["show", ":./page.md"]), "# Page\n\nstaged");
    assert_eq!(home.read("page"), Repository::text("two"));
    // The way out is one.
    home.git(&["restore", "--staged", "--", "page.md"]);
    assert_eq!(home.commit(&["page"]).unwrap().files, ["page.md"]);

    // Staged as deleted, with the file there.
    let home = Repository::new("");
    home.write("other", "two");
    home.git(&["rm", "-q", "--cached", "page.md"]);
    refused(&home, "staged as deleted");

    // A new page staged, then written on.
    let home = Repository::new("");
    home.git(&["rm", "-q", "page.md"]);
    home.git(&["commit", "-q", "-m", "second"]);
    home.write("page", "staged");
    home.git(&["add", "page.md"]);
    home.write("page", "two");
    refused(&home, "another version");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let home = Repository::new("");
        home.write("page", "two");
        home.git(&["update-index", "--chmod=+x", "page.md"]);
        refused(&home, "another version");
        // Of the file itself, it is committed.
        home.git(&["restore", "--staged", "--", "page.md"]);
        let mode = fs::Permissions::from_mode(0o755);
        fs::set_permissions(home.pages().join("page.md"), mode).unwrap();
        home.commit(&["page"]).unwrap();
        let tree = home.git(&["ls-tree", "HEAD", "page.md"]);
        assert!(tree.starts_with("100755"), "{tree}");
    }

    // A conflict, in this page and in another.
    let home = Repository::new("");
    home.write("page", "stashed");
    home.git(&["stash", "-q"]);
    home.write("page", "two");
    home.git(&["commit", "-q", "-a", "-m", "second"]);
    assert!(!home.try_git(&["stash", "pop"]).0);
    refused(&home, "merge conflict");
    home.write("third", "two");
    let unmerged = home.git(&["ls-files", "--unmerged"]);
    assert_eq!(home.commit(&["third"]).unwrap().files, ["third.md"]);
    assert_eq!(home.git(&["ls-files", "--unmerged"]), unmerged);
}

#[test]
fn others_staged_work_of_every_kind_stays_as_it_was() {
    let home = Repository::new("");
    home.write("page", "two");
    home.write("other", "staged");
    home.git(&["add", "other.md"]);
    home.write("other", "edited since");
    home.git(&["rm", "-q", "third.md"]);
    home.git(&["rm", "-q", "--cached", "fourth.md"]);
    home.write("added", "staged");
    home.git(&["add", "added.md"]);
    home.write("meant", "to add");
    home.git(&["add", "-N", "meant.md"]);
    home.write("later", "with no stage");
    let see = || {
        let others = ":(exclude)page.md";
        (
            home.git(&["diff", "--cached"]),
            home.git(&["diff", "--", ".", others]),
            home.git(&["status", "--porcelain", "--", ".", others]),
        )
    };
    let before = see();
    home.commit(&["page"]).unwrap();
    assert_eq!(see(), before);
    assert!(!before.0.is_empty() && !before.1.is_empty());
    // Announced to Git with nothing in it yet, a page commits as any other.
    home.git(&["restore", "--staged", "--", "page.md"]);
    assert_eq!(home.commit(&["meant"]).unwrap().files, ["meant.md"]);
}

/// Git takes a file for unchanged by its times, unless it changed no earlier
/// than the index was written.
#[test]
fn an_edit_in_the_moment_of_its_staging_is_not_hidden() {
    let home = Repository::new("");
    home.git(&["config", "core.trustctime", "false"]);
    home.write("page", "two");
    home.write("other", "aaaa");
    home.git(&["add", "other.md"]);
    let index = fs::File::options();
    let touch = |file: PathBuf| {
        let then = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let file = index.clone().write(true).open(file).unwrap();
        file.set_modified(then).unwrap();
    };
    touch(home.pages().join("other.md"));
    home.git(&["add", "other.md"]);
    home.write("other", "bbbb");
    touch(home.pages().join("other.md"));
    touch(home.top().join(".git/index"));
    assert_eq!(home.status(), ["MM other.md", " M page.md"]);
    touch(home.top().join(".git/index"));
    home.commit(&["page"]).unwrap();
    assert_eq!(home.status(), ["MM other.md"]);
}

#[test]
fn nothing_is_committed_into_a_merge() {
    let take = |home: &Repository| Turn::take(&home.pages(), soon()).unwrap();
    let paths = ["third.md".to_owned()];
    for (begin, end) in [
        ("merge", "merge"),
        ("rebase", "rebase"),
        ("cherry-pick", "cherry-pick"),
    ] {
        let home = Repository::new("");
        home.git(&["switch", "-q", "-c", "theirs"]);
        home.write("page", "theirs");
        home.git(&["commit", "-q", "-a", "-m", "theirs"]);
        home.git(&["switch", "-q", "main"]);
        home.write("page", "ours");
        home.git(&["commit", "-q", "-a", "-m", "ours"]);
        assert!(!home.try_git(&[begin, "theirs"]).0);
        home.write("third", "two");
        let before = home.git(&["rev-parse", "HEAD"]);
        let mut turn = take(&home);
        turn.copy(&paths).unwrap();
        let error = turn.commit("a change", &paths).err().unwrap();
        assert_eq!(error.code, "git_busy");
        assert!(
            error.message.contains(&format!("a {begin} is under way")),
            "{}",
            error.message
        );
        assert_eq!(home.git(&["rev-parse", "HEAD"]), before);
        drop(turn);
        // Ended in time, it is only waited for, and never meets the lock.
        home.git(&["restore", "--", "third.md"]);
        std::thread::scope(|both| {
            let waiting = both.spawn(|| {
                let pages = home.pages();
                let mut turn =
                    Turn::take(&pages, Instant::now() + Duration::from_secs(60)).unwrap();
                fs::write(pages.join("new.md"), "# New\n").unwrap();
                let paths = ["new.md".to_owned()];
                turn.copy(&paths).unwrap();
                turn.commit("a change", &paths).unwrap().unwrap().files
            });
            std::thread::sleep(Duration::from_millis(100));
            home.git(&[end, "--abort"]);
            assert_eq!(waiting.join().unwrap(), ["new.md"]);
        });
        home.is_whole();
    }
}

#[test]
fn a_commit_past_the_brain_survives_is_found_and_its_problems_are_told() {
    let home = std::rc::Rc::new(Repository::new(""));
    let brain = home.brain();
    let commit = |page: &str, words: &str| {
        home.write(page, words);
        let paths = [format!("{page}.md")];
        let done = brain.commit("a change", Some(&paths)).unwrap();
        let told = done.checked.warnings.into_iter();
        (
            done.commit.unwrap(),
            told.map(|found| found.text).collect::<Vec<_>>(),
        )
    };
    assert!(commit("page", "two").1.is_empty());
    // At the same moment: while this one is checked.
    let theirs = home.clone();
    when("checked", move || {
        theirs.write("other", "Of mizzenmasts: see [[nowhere]].");
        theirs.git(&["commit", "-q", "-m", "theirs", "--", "other.md"]);
    });
    let (made, told) = commit("page", "three");
    let text = "committed with Git, unchecked: broken link [[nowhere]] in other.md";
    assert_eq!(told, [text]);
    assert_eq!(
        home.git(&["log", "-1", "--format=%s", &format!("{made}~")]),
        "theirs"
    );
    assert!(home.status().is_empty());
    let asked = crate::Search {
        words: "mizzenmasts".into(),
        ..crate::Search::default()
    };
    assert_eq!(brain.search(&asked).unwrap().found[0].page.path, "other.md");
    // It is told once.
    assert!(commit("page", "four").1.is_empty());
}

#[test]
fn what_git_stores_otherwise_is_stored_so() {
    let home = Repository::new("");
    home.git(&["config", "filter.upper.clean", "tr a-z A-Z"]);
    home.git(&["config", "filter.upper.required", "true"]);
    // Not committed, nor named: Git reads it all the same.
    fs::write(home.top().join(".gitattributes"), "page.md filter=upper\n").unwrap();
    home.write("page", "two");
    home.commit(&["page"]).unwrap();
    assert_eq!(home.of_head("page"), "# PAGE\n\nTWO");
    assert_eq!(home.status(), ["?? .gitattributes"]);
    // A filter that fails lets nothing through as it is.
    home.git(&["config", "filter.upper.clean", "false"]);
    home.write("page", "three");
    assert_eq!(home.commit(&["page"]).unwrap_err().code, "git_failed");
    home.is_whole();
}

#[test]
fn all_is_everything_in_the_brain_and_nothing_beside_it() {
    let home = Repository::new("notes");
    let top = home.top();
    fs::write(top.join("beside.txt"), "not the brain's").unwrap();
    home.write("page", "two");
    home.write("new", "two");
    fs::remove_file(home.pages().join("other.md")).unwrap();
    fs::write(home.pages().join("a picture [1].png"), [0_u8, 255, 1]).unwrap();
    fs::write(home.pages().join("ignored.tmp"), "x").unwrap();
    fs::write(home.pages().join(".gitignore"), "*.tmp\n").unwrap();
    fs::create_dir(home.pages().join("own")).unwrap();
    super::git::out(super::git::git(&home.pages().join("own")).args(["init", "-q"])).unwrap();
    fs::write(home.pages().join("own/x.md"), "x").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("page.md", home.pages().join("link.md")).unwrap();

    let brain = home.brain();
    let done = brain.commit("all of it", None).unwrap();
    let mut files = vec![
        ".gitignore",
        "a picture [1].png",
        "new.md",
        "other.md",
        "page.md",
    ];
    if cfg!(unix) {
        files.insert(2, "link.md");
    }
    assert_eq!(done.files, files);
    let told = &done.checked.warnings;
    assert!(told.len() == 1 && told[0].text.starts_with("own/ is a Git repository"));
    assert_eq!(home.status(), ["?? beside.txt", "?? notes/own/"]);
    if cfg!(unix) {
        let tree = home.git(&["ls-tree", "HEAD", "link.md"]);
        assert!(tree.starts_with("120000"), "{tree}");
    }
    assert!(brain.commit("again", None).unwrap().commit.is_none());

    let refused = |path: &str| {
        let error = brain
            .commit("a change", Some(&[path.to_owned()]))
            .unwrap_err();
        assert_eq!(error.code, "bad_request", "{path}");
        error.message
    };
    assert!(refused("ignored.tmp").contains("Git ignores it"));
    assert!(refused("nowhere.md").contains("no such file"));
    for path in ["../beside.txt", "/beside.txt"] {
        assert!(refused(path).contains("not in the brain's folder"));
    }
    // Named in full, and a folder for all in it.
    home.write("page", "three");
    let whole = home.pages().join("page.md").display().to_string();
    assert_eq!(
        brain.commit("x", Some(&[whole])).unwrap().files,
        ["page.md"]
    );
    fs::create_dir(home.pages().join("deep")).unwrap();
    home.write("deep/one", "x");
    home.write("deep/two", "x");
    let done = brain.commit("x", Some(&["deep".into()])).unwrap();
    assert_eq!(done.files, ["deep/one.md", "deep/two.md"]);
    home.is_whole();
}

#[test]
fn the_first_commit_of_a_repository_is_like_any_other() {
    let dir = tempfile::tempdir().unwrap();
    let home = Repository { dir, sub: "" };
    fs::create_dir_all(home.pages()).unwrap();
    assert_eq!(home.commit(&["page"]).unwrap_err().code, "no_repository");
    home.git(&["init", "-q", "-b", "main"]);
    home.write("page", "one");
    let error = home.commit(&["page"]).map(|done| done.commit);
    // With no name to commit by, Git says what to do.
    if let Err(error) = error {
        assert!(error.message.contains("user.email"), "{}", error.message);
        home.git(&["config", "user.name", "Robin"]);
        home.git(&["config", "user.email", "robin@example.invalid"]);
        assert_eq!(home.commit(&["page"]).unwrap().files, ["page.md"]);
    }
    assert!(home.status().is_empty());
    home.is_whole();
}

#[test]
fn a_linked_work_tree_has_a_committer_of_its_own() {
    let home = Repository::new("");
    let tree = home.dir.path().join("tree");
    home.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "side",
        tree.to_str().unwrap(),
    ]);
    fs::write(tree.join("page.md"), Repository::text("two")).unwrap();
    let brain = Brain::open(&Places {
        pages: tree.clone(),
        ..home.places()
    });
    let done = brain
        .unwrap()
        .commit("x", Some(&["page.md".into()]))
        .unwrap();
    assert_eq!(done.files, ["page.md"]);
    assert_eq!(home.git(&["show", "side:page.md"]), "# Page\n\ntwo");
    assert!(home.status().is_empty() && !folder_of(&home.top()).exists());
}

fn folder_of(top: &Path) -> PathBuf {
    top.join(".git/ahjo-brain")
}
