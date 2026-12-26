//! Pushing to a remote that is away, refuses, or has moved on, and pulling
//! from it. The remote is a folder beside the brain, and another clone works
//! on it too.

use super::*;

/// A brain whose branch goes to a remote, and another clone of that.
pub struct Pair {
    pub home: Repository,
    /// Every commit the brain acknowledged.
    made: Vec<String>,
    others: usize,
}

impl Pair {
    pub fn new() -> Pair {
        let home = Repository::new("");
        let pair = Pair {
            home,
            made: Vec::new(),
            others: 0,
        };
        let remote = pair.at("remote");
        pair.home
            .git(&["init", "-q", "--bare", "-b", "main", &remote]);
        pair.home.git(&["remote", "add", "origin", &remote]);
        pair.home.git(&["push", "-q", "-u", "origin", "main"]);
        pair.home.git(&["clone", "-q", &remote, &pair.at("other")]);
        pair
    }

    fn at(&self, name: &str) -> String {
        let place = self.home.dir.path().join(name);
        place.to_str().unwrap().to_owned()
    }

    /// Git in the other clone.
    fn other(&self, args: &[&str]) -> String {
        let other = self.at("other");
        let who = ["-C", &other, "-c", "user.name=Kim"];
        let mail = ["-c", "user.email=kim@example.invalid"];
        self.home.git(&[&who[..], &mail, args].concat())
    }

    /// The other clone commits to a page of its own, and pushes.
    pub fn other_pushes(&mut self) -> String {
        self.others += 1;
        let page = format!("theirs{}.md", self.others);
        self.other(&["pull", "-q", "--no-rebase"]);
        fs::write(Path::new(&self.at("other")).join(&page), "# Theirs\n").unwrap();
        self.other(&["add", "-A"]);
        self.other(&["commit", "-q", "-m", "theirs"]);
        self.other(&["push", "-q"]);
        self.other(&["rev-parse", "HEAD"])
    }

    fn commits(&mut self, brain: &Brain, words: &str, is_local: bool) {
        self.home.write("page", words);
        let message = Message {
            is_trial: false,
            text: "a change",
            is_local,
        };
        let done = brain.commit(message, Some(&["page.md".into()])).unwrap();
        self.made.push(done.commit.unwrap());
    }

    pub fn of_remote(&self) -> String {
        self.home
            .git(&["--git-dir", &self.at("remote"), "rev-parse", "main"])
    }

    fn head(&self) -> String {
        self.home.git(&["rev-parse", "HEAD"])
    }

    /// What the server must not change by itself: HEAD, Git's index, and the
    /// bytes of every page.
    fn as_is(&self) -> (String, String, Vec<(PathBuf, Vec<u8>)>) {
        let mut pages: Vec<_> = (fs::read_dir(self.home.pages()).unwrap().flatten())
            .filter(|entry| entry.file_type().unwrap().is_file())
            .map(|entry| (entry.path(), fs::read(entry.path()).unwrap()))
            .collect();
        pages.sort();
        (self.head(), self.home.git(&["ls-files", "--stage"]), pages)
    }

    /// Every acknowledged commit is in HEAD's history and on the remote.
    #[track_caller]
    fn all_is_pushed(&self) {
        let remote = self.of_remote();
        for made in &self.made {
            for of in ["HEAD", &remote] {
                self.home.git(&["merge-base", "--is-ancestor", made, of]);
            }
        }
        self.home.is_whole();
    }
}

#[test]
fn a_failed_push_is_shown_until_one_succeeds() {
    let mut pair = Pair::new();
    let before = pair.of_remote();
    fs::rename(pair.at("remote"), pair.at("away")).unwrap();
    let brain = pair.home.brain();
    pair.commits(&brain, "two", false);
    brain.remote.push_now();
    let unpushed = brain.unpushed().unwrap();
    assert!(!unpushed.is_behind);
    assert!(
        unpushed
            .why
            .contains("does not appear to be a git repository")
    );
    // So does the next server say, and since when.
    drop(brain);
    let brain = pair.home.brain();
    assert_eq!(brain.unpushed().unwrap().since, unpushed.since);
    pair.commits(&brain, "three", false);
    brain.remote.push_now();
    assert_eq!(brain.unpushed().unwrap().since, unpushed.since);

    fs::rename(pair.at("away"), pair.at("remote")).unwrap();
    assert_eq!(pair.of_remote(), before);
    brain.remote.push_now();
    assert_eq!(brain.unpushed(), None);
    pair.all_is_pushed();
    drop(brain);
    assert_eq!(pair.home.brain().unpushed(), None);
}

#[test]
fn a_refused_push_is_not_tried_again_until_something_changed() {
    use std::os::unix::fs::PermissionsExt;
    let mut pair = Pair::new();
    let (hook, asked) = (pair.at("remote/hooks/pre-receive"), pair.at("asked"));
    fs::create_dir_all(pair.at("remote/hooks")).unwrap();
    fs::write(
        &hook,
        format!("#!/bin/sh\necho x >> '{asked}'\necho not today >&2\nexit 1\n"),
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let times = || fs::read_to_string(&asked).map_or(0, |text| text.lines().count());
    let brain = pair.home.brain();
    pair.commits(&brain, "two", true);
    let pusher = &brain.remote;
    pusher.push_now();
    assert_eq!(times(), 0, "nothing was due");
    pair.commits(&brain, "three", false);
    until("it was refused", || brain.unpushed().is_some());
    assert!(brain.unpushed().unwrap().why.contains("not today"));
    assert_eq!(times(), 1);
    // Woken with nothing changed, also after a start.
    pusher.push();
    drop(brain);
    let brain = pair.home.brain();
    brain.remote.push();
    drop(brain);
    assert_eq!(times(), 1);
    let brain = pair.home.brain();
    pair.commits(&brain, "four", false);
    until("the new commit was tried", || times() == 2);
    fs::remove_file(&hook).unwrap();
    brain.remote.push_now();
    assert_eq!(brain.unpushed(), None);
    pair.all_is_pushed();
}

/// Stopped while Git holds its lock on the remote's branch here, which it
/// does as long as this hook runs.
#[test]
fn a_push_ended_with_the_brain_leaves_no_lock() {
    use std::os::unix::fs::PermissionsExt;
    let mut pair = Pair::new();
    let hook = pair.home.top().join(".git/hooks/reference-transaction");
    let lock = (pair.home.top()).join(".git/refs/remotes/origin/main.lock");
    let brain = pair.home.brain();
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(
        &hook,
        "#!/bin/sh\ngrep -q refs/remotes/origin/main || exit 0\n\
         [ \"$1\" = prepared ] || exit 0\n\
         while [ -e .git/refs/remotes/origin/main.lock ]; do sleep 0.1; done >/dev/null 2>&1\n",
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    pair.commits(&brain, "two", false);
    until("Git holds the lock", || lock.exists());
    drop(brain);
    assert!(!lock.exists(), "the lock was left");
    fs::remove_file(&hook).unwrap();
    let brain = pair.home.brain();
    brain.remote.push_now();
    assert_eq!(brain.unpushed(), None);
    pair.all_is_pushed();
}

#[test]
fn behind_the_remote_it_changes_nothing_and_a_pull_mends_it() {
    let mut pair = Pair::new();
    let brain = pair.home.brain();
    let mut theirs = Vec::new();
    for turn in 0..3 {
        theirs.push(pair.other_pushes());
        pair.commits(&brain, &format!("turn {turn}"), false);
        pair.home.write("other", &format!("edited {turn}"));
        let before = pair.as_is();
        brain.remote.push_now();
        let unpushed = brain.unpushed().unwrap();
        assert!(unpushed.is_behind, "{unpushed:?}");
        assert!(unpushed.why.contains("run brain pull"), "{unpushed:?}");
        assert_eq!(pair.as_is(), before);
        // Commits go on meanwhile.
        pair.commits(&brain, &format!("turn {turn}, and on"), false);
        // And they push once more, between our fetch and our push.
        if turn == 1 {
            let other = pair.at("other");
            let home = pair.home.dir.path().to_owned();
            when("merged", move || push_from(&other, &home));
        }
        let (brought, _) = brain.pull().unwrap();
        WATCH.set(None);
        assert_eq!(brought, 2, "theirs and the merge");
        if turn == 1 {
            assert!(brain.unpushed().unwrap().is_behind);
            brain.pull().unwrap();
        }
        assert_eq!(brain.unpushed(), None);
        pair.all_is_pushed();
        assert_eq!(
            pair.home.read("other"),
            Repository::text(&format!("edited {turn}"))
        );
        assert!(pair.home.pages().join("theirs1.md").exists());
    }
    for theirs in theirs {
        pair.home
            .git(&["merge-base", "--is-ancestor", &theirs, "HEAD"]);
    }
}

/// The other clone commits and pushes, as [`Pair::other_pushes`] does.
fn push_from(other: &str, home: &Path) {
    let does = format!(
        "cd '{other}' && git pull -q --no-rebase && echo '# Late' > late.md && git add -A && \
         git -c user.name=Kim -c user.email=kim@example.invalid commit -q -m late && git push -q"
    );
    let done = Command::new("sh")
        .args(["-c", &does])
        .env("GIT_CONFIG_GLOBAL", home.join("none"))
        .output()
        .unwrap();
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
}

#[test]
fn killed_at_any_step_the_next_server_pushes_what_was_acknowledged() {
    for is_behind in [false, true] {
        for point in ["done", "to push", "pushed", "fetched after"] {
            let mut pair = Pair::new();
            if is_behind {
                pair.other_pushes();
            }
            pair.home.write("page", "two");
            let is_met = is_behind || point != "fetched after";
            assert_eq!(pair.home.die(point, "push"), is_met, "{point}");
            let made = pair.head();
            pair.made.push(made);
            let before = pair.as_is();
            let brain = pair.home.brain();
            brain.remote.push_now();
            assert_eq!(pair.as_is(), before, "{point}");
            assert_eq!(brain.unpushed().is_some(), is_behind, "{point}");
            if is_behind {
                brain.pull().unwrap();
            }
            assert_eq!(brain.unpushed(), None, "{point}");
            pair.all_is_pushed();
        }
    }
}

#[test]
fn a_commit_that_is_not_to_be_pushed_waits_for_one_that_is() {
    let mut pair = Pair::new();
    let before = pair.of_remote();
    let brain = pair.home.brain();
    pair.commits(&brain, "two", true);
    drop(brain);
    let brain = pair.home.brain();
    brain.remote.push_now();
    assert_eq!((pair.of_remote(), brain.unpushed()), (before, None));
    pair.commits(&brain, "three", false);
    pair.commits(&brain, "four", true);
    brain.remote.push_now();
    assert_eq!(pair.of_remote(), pair.made[1]);
    brain.pull().unwrap();
    pair.all_is_pushed();
}

#[test]
fn a_commit_that_is_not_to_be_pushed_stays_also_after_a_pull_past_the_brain() {
    for how in ["--no-rebase", "--rebase"] {
        let mut pair = Pair::new();
        let theirs = pair.other_pushes();
        let brain = pair.home.brain();
        pair.commits(&brain, "two", false);
        brain.remote.push_now();
        pair.commits(&brain, "three", true);
        pair.home.git(&["pull", "-q", "--no-edit", how]);
        brain.remote.push_now();
        assert_eq!(pair.of_remote(), theirs, "{how}");
        let unpushed = brain.unpushed().unwrap();
        assert!(unpushed.why.contains("asked not to be pushed"), "{how}");
        // Either of these is the word it waits for.
        match how {
            "--rebase" => pair.commits(&brain, "four", false),
            _ => drop(brain.pull().unwrap()),
        }
        brain.remote.push_now();
        assert_eq!((brain.unpushed(), pair.of_remote()), (None, pair.head()));
    }
}

#[test]
fn a_commit_that_is_not_to_be_pushed_stays_also_when_it_was_interrupted_and_rebased() {
    // Before these Git's lock is held, and Git refuses to rebase.
    for point in ["released", "done"] {
        let mut pair = Pair::new();
        let brain = pair.home.brain();
        pair.commits(&brain, "two", false);
        // Before the remote has more, so that this one is there.
        brain.remote.push_now();
        let theirs = pair.other_pushes();
        pair.commits(&brain, "three", false);
        brain.remote.push_now();
        drop(brain);
        pair.home.write("page", "four");
        assert!(pair.home.die(point, "push none"), "{point}");
        assert_eq!(pair.home.read("page"), Repository::text("four"));
        pair.home.git(&["pull", "-q", "--rebase"]);
        let brain = pair.home.brain();
        brain.remote.push_now();
        assert_eq!(pair.of_remote(), theirs, "{point}");
        let unpushed = brain.unpushed().unwrap();
        assert!(unpushed.why.contains("asked not to be pushed"), "{point}");
    }
}

#[test]
fn a_commit_that_is_not_to_be_pushed_stays_when_it_is_made_while_a_push_begins() {
    let mut pair = Pair::new();
    let theirs = pair.other_pushes();
    pair.home.write("page", "two");
    let commits = |home: &Repository, is_local: bool| {
        let mut turn = Turn::take(&home.pages(), patient()).unwrap();
        turn.is_local = is_local;
        turn.copy(&["page.md".into()]).unwrap();
        turn.commit("a change", &["page.md".into()]).unwrap();
    };
    commits(&pair.home, false);
    let pages = pair.home.pages();
    let home = std::rc::Rc::new(pair.home);
    let other = home.clone();
    when("due is read", move || {
        other.write("page", "three");
        commits(&other, true);
        other.git(&["pull", "-q", "--no-edit", "--no-rebase"]);
    });
    let unpushed = crate::remote::Pusher::once(&pages);
    WATCH.set(None);
    assert!(unpushed.unwrap().why.contains("asked not to be pushed"));
    let remote = home.dir.path().join("remote");
    let there = home.git(&["--git-dir", remote.to_str().unwrap(), "rev-parse", "main"]);
    assert_eq!(there, theirs);
}

#[test]
fn what_could_not_be_fetched_is_asked_for_again() {
    let mut pair = Pair::new();
    let theirs = pair.other_pushes();
    let seen = || pair.home.git(&["rev-parse", "origin/main"]);
    let before = seen();
    // Git cannot write where the remote's branch was last seen.
    let held = pair.home.top().join(".git/refs/remotes/origin/main.lock");
    fs::write(&held, "").unwrap();
    let brain = pair.home.brain();
    pair.home.write("page", "two");
    brain.commit("a change", Some(&["page.md".into()])).unwrap();
    brain.remote.push_now();
    let unpushed = brain.unpushed().unwrap();
    assert!(unpushed.is_behind, "{unpushed:?}");
    assert!(
        unpushed.why.contains("could not be fetched"),
        "{unpushed:?}"
    );
    assert_eq!(seen(), before);
    fs::remove_file(&held).unwrap();
    // By itself, with nothing new to push and nobody asking.
    until("it was fetched", || seen() == theirs);
    until("it says so", || {
        !(brain.unpushed().unwrap().why).contains("could not be fetched")
    });
}

#[test]
fn with_no_remote_there_is_nothing_to_say_and_with_no_branch_there_is() {
    let home = Repository::new("");
    home.write("page", "two");
    let brain = home.brain();
    brain.commit("a change", Some(&["page.md".into()])).unwrap();
    brain.remote.push_now();
    assert_eq!(brain.unpushed(), None);
    assert_eq!(brain.pull().unwrap_err().code, "no_remote");
    home.git(&["remote", "add", "origin", "/nowhere"]);
    brain.remote.push_now();
    let unpushed = brain.unpushed().unwrap();
    assert!(unpushed.why.contains("git push -u"), "{unpushed:?}");
}

#[test]
fn a_pull_that_would_lose_an_edit_is_refused_and_a_conflict_is_the_users() {
    // The user's settings would stash, rebase or only go forward.
    for settings in [
        &[][..],
        &["merge.autoStash", "true", "pull.rebase", "true"],
        &["merge.ff", "only", "rebase.autoStash", "true"],
    ] {
        let mut pair = Pair::new();
        for pairs in settings.chunks(2) {
            pair.home.git(&["config", pairs[0], pairs[1]]);
        }
        let other = PathBuf::from(pair.at("other"));
        fs::write(other.join("page.md"), Repository::text("theirs")).unwrap();
        pair.other(&["commit", "-q", "-a", "-m", "theirs"]);
        pair.other(&["push", "-q"]);
        let brain = pair.home.brain();

        for is_staged in [false, true] {
            pair.home.write("page", "mine");
            if is_staged {
                pair.home.git(&["add", "page.md"]);
            }
            let before = pair.as_is();
            let refused = brain.pull().unwrap_err();
            assert_eq!(refused.code, "pull_refused", "{refused}");
            assert!(refused.message.contains("page.md"), "{refused}");
            assert_eq!(pair.as_is(), before);
        }
        pair.home.git(&["restore", "--staged", "page.md"]);
        pair.commits(&brain, "mine", false);
        let conflict = brain.pull().unwrap_err();
        assert_eq!(conflict.code, "merge_conflict", "{conflict}");
        pair.home.write("other", "meanwhile");
        let mut turn = Turn::take(&pair.home.pages(), soon()).unwrap();
        turn.copy(&["other.md".into()]).unwrap();
        let busy = turn.commit("a change", &["other.md".into()]);
        assert!(busy.err().unwrap().message.contains("merge is under way"));
        drop(turn);
        pair.home.write("page", "both");
        pair.home.git(&["add", "page.md"]);
        pair.home.git(&["commit", "-q", "--no-edit"]);
        brain.pull().unwrap();
        assert_eq!(brain.unpushed(), None);
        pair.all_is_pushed();
        assert_eq!(pair.home.read("other"), Repository::text("meanwhile"));
    }
}

#[track_caller]
pub fn until(what: &str, is_so: impl Fn() -> bool) {
    let began = Instant::now();
    while !is_so() {
        assert!(began.elapsed() < Duration::from_secs(60), "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A killed Git leaves its lock on the remote's branch here. The push still
/// arrives and Git calls it done, so nothing else tells.
#[test]
fn a_lock_that_stays_is_told_of_and_left() {
    let mut pair = Pair::new();
    let held = pair.home.top().join(".git/refs/remotes/origin/main.lock");
    let ago = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
    let lock = fs::File::create(&held).unwrap();
    lock.set_modified(ago).unwrap();
    // Also by one that has committed nothing yet.
    let brain = pair.home.brain();
    brain.remote.push_now();
    assert!(brain.stuck_lock().is_some());
    lock.set_modified(std::time::SystemTime::now()).unwrap();
    pair.commits(&brain, "two", false);
    brain.remote.push_now();
    pair.all_is_pushed();
    assert_eq!(brain.unpushed(), None);
    assert_eq!(brain.stuck_lock(), None, "somebody may hold it still");
    lock.set_modified(ago).unwrap();
    let told = brain.stuck_lock().unwrap();
    assert!(told.contains(held.to_str().unwrap()), "{told}");
    // So does the next server, with nothing to push.
    drop(brain);
    let brain = pair.home.brain();
    brain.remote.push_now();
    assert_eq!(brain.stuck_lock(), Some(told));
    assert!(brain.pull().is_err());
    assert!(held.exists(), "it may be somebody's");
    fs::remove_file(&held).unwrap();
    assert_eq!(brain.stuck_lock(), None);
    brain.pull().unwrap();
}

/// Git says nothing of one, and packs nothing while it is there.
#[test]
fn a_maintenance_lock_is_told_of_once_it_is_old_and_nobody_has_it() {
    let pair = Pair::new();
    let brain = pair.home.brain();
    brain.remote.push_now();
    assert_eq!(brain.stuck_maintenance(), None);
    let path = pair.home.top().join(".git/objects/maintenance.lock");
    let hours = |hours: u64| std::time::SystemTime::now() - Duration::from_secs(hours * 60 * 60);
    let held = fs::File::create(&path).unwrap();
    held.set_modified(hours(11)).unwrap();
    assert_eq!(brain.stuck_maintenance(), None, "it may be at work");
    held.set_modified(hours(13)).unwrap();
    #[cfg(target_os = "linux")]
    assert_eq!(brain.stuck_maintenance(), None, "somebody has it open");
    drop(held);
    let told = brain.stuck_maintenance().unwrap();
    assert!(told.contains(path.to_str().unwrap()), "{told}");
    assert!(path.exists(), "it is a person's to delete");
    fs::remove_file(&path).unwrap();
    assert_eq!(brain.stuck_maintenance(), None);
}

#[test]
fn a_pull_ends_with_the_server_and_changes_nothing() {
    let mut pair = Pair::new();
    pair.other_pushes();
    let asked = pair.home.dir.path().join("asked");
    // A remote that never answers, for as long as the test's folder is there.
    let silent = format!(
        "touch '{0}'; while [ -e '{0}' ]; do sleep 0.1; done; :",
        asked.display()
    );
    (pair.home).git(&["config", "remote.origin.uploadpack", &silent]);
    let brain = pair.home.brain();
    let before = pair.as_is();
    let error = std::thread::scope(|all| {
        let pull = all.spawn(|| brain.pull().unwrap_err());
        until("the remote is asked", || asked.exists());
        brain.close();
        pull.join().unwrap()
    });
    assert_eq!(error.code, "no_remote");
    assert!(error.message.contains("server stopped"), "{error}");
    assert_eq!(pair.as_is(), before);
}
