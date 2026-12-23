//! Git worktrees owned by relay runs. Git is always invoked directly.
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Debug)]
pub struct Worktree {
    pub path: PathBuf,
    pub checkout: PathBuf,
    pub branch: String,
    pub base: String,
}

pub struct Workspaces {
    root: PathBuf,
    repositories: BTreeMap<String, PathBuf>,
}
impl Workspaces {
    pub fn new(root: impl Into<PathBuf>, repositories: BTreeMap<String, PathBuf>) -> Self {
        Self {
            root: root.into(),
            repositories,
        }
    }
    pub fn checkout(&self, repository: &str) -> Option<&Path> {
        self.repositories.get(repository).map(PathBuf::as_path)
    }
    /// The run's branch starts at `commit` when one is given, else at the
    /// head of `base`; `base` stays the branch the run lands on.
    pub fn prepare(
        &self,
        run: &str,
        repository: &str,
        base: &str,
        commit: &str,
    ) -> Result<Worktree, crate::Error> {
        (|| -> io::Result<Worktree> {
            if !run.starts_with("run_")
                || !run.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid run id",
                ));
            }
            let checkout = self
                .checkout(repository)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no checkout"))?
                .to_path_buf();
            let branch = ahjo_relay_model::run_branch(run);
            let base = if base.is_empty() {
                git(&checkout, ["symbolic-ref", "--quiet", "--short", "HEAD"])?
            } else {
                base.to_owned()
            };
            // Resolve as a commit, and reject option-like values.
            if base.starts_with('-') {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid base"));
            }
            git(
                &checkout,
                [
                    "rev-parse",
                    "--verify",
                    &format!("refs/heads/{base}^{{commit}}"),
                ],
            )?;
            let start = if commit.is_empty() {
                format!("refs/heads/{base}")
            } else {
                if commit.starts_with('-') {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "invalid commit",
                    ));
                }
                git(
                    &checkout,
                    ["rev-parse", "--verify", &format!("{commit}^{{commit}}")],
                )
                .map_err(|error| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("commit {commit} is not in {repository}: {error}"),
                    )
                })?
            };
            fs::create_dir_all(&self.root)?;
            let path = self.root.join(run);
            reserve(&path)?;
            if let Err(error) = git(&checkout, ["branch", &branch, &start]) {
                fs::remove_dir(&path)?;
                return Err(error);
            }
            let added = add_worktree(&checkout, &path, &[], OsStr::new(&branch));
            if let Err(error) = added {
                let cleanup = cleanup_failed_add(&checkout, &path)
                    .and_then(|()| git(&checkout, ["branch", "-D", &branch]).map(|_| ()));
                return Err(with_cleanup(error, cleanup));
            }
            Ok(Worktree {
                path,
                checkout,
                branch,
                base,
            })
        })()
        .map_err(crate::error::io)
    }
    pub fn commit_turn(
        &self,
        tree: &Worktree,
        run: &str,
        node: &str,
        attempt: i64,
    ) -> Result<Option<String>, crate::Error> {
        (|| -> io::Result<Option<String>> {
            git(&tree.path, ["add", "-A"])?;
            let output = Command::new("git")
                .current_dir(&tree.path)
                .args(["diff", "--cached", "--quiet", "--exit-code"])
                .output()?;
            match output.status.code() {
                Some(0) => return Ok(None),
                Some(1) => (),
                _ => {
                    return Err(io::Error::other(
                        String::from_utf8_lossy(&output.stderr).into_owned(),
                    ));
                }
            }
            git(
                &tree.path,
                [
                    "commit",
                    "-m",
                    &format!("Run {run} step {node} attempt {attempt}"),
                ],
            )?;
            Ok(Some(git(&tree.path, ["rev-parse", "HEAD"])?))
        })()
        .map_err(crate::error::io)
    }
    /// Removes the run's worktree and branch, and the refs the run shared on
    /// origin: its branch, and each turn ref in `published` (reference to the
    /// commit its node pushed). A shared ref is deleted only while it still
    /// points where Ahjo pushed it; one that moved or that Ahjo has no
    /// record of is left, and said in the notes returned.
    pub fn remove(
        &self,
        tree: &Worktree,
        force: bool,
        published: &BTreeMap<String, String>,
    ) -> Result<Vec<String>, crate::Error> {
        (|| -> io::Result<Vec<String>> {
            if force {
                let notes = remove_shared_refs(tree, published)?;
                if tree.path.exists() {
                    git(
                        &tree.checkout,
                        [
                            OsStr::new("worktree"),
                            OsStr::new("remove"),
                            OsStr::new("--force"),
                            tree.path.as_os_str(),
                        ],
                    )?;
                }
                git(&tree.checkout, ["branch", "-D", &tree.branch])?;
                return Ok(notes);
            }
            if tree.path.exists() {
                let output = Command::new("git")
                    .current_dir(&tree.path)
                    .args([
                        "status",
                        "--porcelain=v1",
                        "--ignored",
                        "--untracked-files=all",
                        "-z",
                    ])
                    .output()?;
                if !output.status.success() {
                    return Err(io::Error::other(format!(
                        "git status: {}",
                        String::from_utf8_lossy(&output.stderr).trim()
                    )));
                }
                if !output.stdout.is_empty() {
                    return Err(io::Error::other(
                        "worktree contains uncommitted or ignored files",
                    ));
                }
            }
            let base_ref = format!("refs/heads/{}", tree.base);
            git(
                &tree.checkout,
                ["merge-base", "--is-ancestor", &tree.branch, &base_ref],
            )?;
            let notes = remove_shared_refs(tree, published)?;
            // Branch deletion checks HEAD. A detached temporary worktree puts HEAD on
            // the recorded base without touching the user's checkout.
            let check = self
                .root
                .join(format!(".land-{}", tree.branch.replace('/', "-")));
            reserve(&check)?;
            if let Err(error) =
                add_worktree(&tree.checkout, &check, &["--detach"], OsStr::new(&base_ref))
            {
                return Err(with_cleanup(
                    error,
                    cleanup_failed_add(&tree.checkout, &check),
                ));
            }
            let result = (|| {
                if tree.path.exists() {
                    git(
                        &tree.checkout,
                        [
                            OsStr::new("worktree"),
                            OsStr::new("remove"),
                            OsStr::new("--"),
                            tree.path.as_os_str(),
                        ],
                    )?;
                }
                let remote = format!("branch.{}.remote=.", tree.branch);
                let merge = format!("branch.{}.merge={base_ref}", tree.branch);
                git(
                    &check,
                    ["-c", &remote, "-c", &merge, "branch", "-d", &tree.branch],
                )?;
                Ok(())
            })();
            let cleanup = git(
                &tree.checkout,
                [
                    OsStr::new("worktree"),
                    OsStr::new("remove"),
                    OsStr::new("--"),
                    check.as_os_str(),
                ],
            );
            result.and(cleanup.map(|_| ())).map(|()| notes)
        })()
        .map_err(crate::error::io)
    }
}
/// A run with steps on other environments pushed its branch and their turns
/// to the checkout's `origin` (`run_workspace::prepare_placed_turn`); landing
/// or removing the run deletes them there too, each with a lease on the
/// object Ahjo pushed, so nobody's later push is lost. A run that never
/// pushed has no remote-tracking branch and touches no remote.
fn remove_shared_refs(
    tree: &Worktree,
    published: &BTreeMap<String, String>,
) -> io::Result<Vec<String>> {
    let tracking = format!("refs/remotes/origin/{}", tree.branch);
    // Pushing the run branch set its remote-tracking ref: where Ahjo last
    // pushed it. Without one, this run shared nothing.
    let Ok(pushed) = git(
        &tree.checkout,
        [
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{tracking}^{{commit}}"),
        ],
    ) else {
        return Ok(Vec::new());
    };
    let run = tree.branch.trim_start_matches("ahjo/run-");
    let turns = format!("refs/ahjo/turns/{run}/*");
    let branch = format!("refs/heads/{}", tree.branch);
    let mut expected = published.clone();
    expected.insert(branch.clone(), pushed);
    let listed = git(&tree.checkout, ["ls-remote", "origin", &branch, &turns])?;
    let mut leases = Vec::new();
    let mut notes = Vec::new();
    let mut branch_left = false;
    for (oid, reference) in listed.lines().filter_map(|line| line.split_once('\t')) {
        match expected.get(reference) {
            Some(want) if want == oid => leases.push((reference.to_owned(), oid.to_owned())),
            other => {
                branch_left |= reference == branch;
                notes.push(match other {
                    Some(want) => format!(
                        "left {reference} on origin: it moved to {oid} since Ahjo pushed {want}"
                    ),
                    None => {
                        format!("left {reference} on origin: Ahjo has no record of pushing it")
                    }
                });
            }
        }
    }
    if !leases.is_empty() {
        // The lease makes the remote refuse a deletion if the ref moved
        // after it was listed; that refusal fails the removal.
        let mut args = vec!["push".to_owned(), "--quiet".into()];
        for (reference, oid) in &leases {
            args.push(format!("--force-with-lease={reference}:{oid}"));
        }
        args.push("origin".into());
        args.extend(leases.iter().map(|(reference, _)| format!(":{reference}")));
        git(&tree.checkout, &args)?;
    }
    if !branch_left {
        // The push removed the remote-tracking branch with it on current
        // git; make sure, so a later removal does not try the remote again.
        let _ = Command::new("git")
            .current_dir(&tree.checkout)
            .args(["update-ref", "-d", &tracking])
            .output();
    }
    Ok(notes)
}

fn git<I, S>(cwd: &Path, args: I) -> io::Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    said(Command::new("git").current_dir(cwd).args(args))
}

/// `git worktree`, answering in English for [`spoiled`] to read. Only the
/// language is set: a hook that runs keeps the user's encoding.
fn git_worktree(checkout: &Path, args: &[&OsStr]) -> io::Result<String> {
    said(
        Command::new("git")
            .current_dir(checkout)
            .env("LANGUAGE", "C")
            .arg("worktree")
            .args(args),
    )
}

fn said(command: &mut Command) -> io::Result<String> {
    let output = command.output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "git: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Adds a worktree of `at` at `path`, which holds nothing yet. Every
/// worktree the engine makes is made here.
///
/// Git lists all of a repository's worktrees while it adds one, and prunes
/// those that look unfinished in the upkeep it starts after a commit. So an
/// add fails now and then beside another add, or beside anyone's commit in
/// the same repository. Ours wait for each other; one that somebody else's
/// git spoiled is made again.
pub(crate) fn add_worktree(
    checkout: &Path,
    path: &Path,
    options: &[&str],
    at: &OsStr,
) -> io::Result<()> {
    let shared = git(
        checkout,
        ["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let lock = crate::write::file_lock(Path::new(&shared));
    let _one = lock.lock().unwrap_or_else(|e| e.into_inner());
    // What is cleared between tries is only ever what a try left.
    if fs::read_dir(path).is_ok_and(|mut held| held.next().is_some()) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} is there already and not empty", path.display()),
        ));
    }
    let mut args = vec![OsStr::new("add")];
    args.extend(options.iter().map(OsStr::new));
    args.extend([path.as_os_str(), at]);
    again_if_spoiled(
        || git_worktree(checkout, &args).map(|_| ()),
        || cleanup_failed_add(checkout, path),
    )
}

/// Tries `add` up to five times while it fails as one does that another git
/// process spoiled. What it left is cleared before the next try; a clearing
/// spoiled the same way is tried again too, and nothing is added over what
/// could not be cleared.
fn again_if_spoiled(
    mut add: impl FnMut() -> io::Result<()>,
    mut clear: impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    let mut failed = match add() {
        Err(error) if spoiled(&error.to_string()) => error,
        other => return other,
    };
    for tried in 1..5 {
        // The other git is given time to finish.
        std::thread::sleep(std::time::Duration::from_millis(20 * tried));
        match clear() {
            Ok(()) => {}
            Err(cleanup) if spoiled(&cleanup.to_string()) => continue,
            cleanup => return Err(with_cleanup(failed, cleanup)),
        }
        match add() {
            Err(error) if spoiled(&error.to_string()) => failed = error,
            other => return other,
        }
    }
    Err(failed)
}

/// What git says when a worktree's record under `.git/worktrees` was pruned
/// while it was being made, or another's was read before it was whole.
fn spoiled(error: &str) -> bool {
    let vanished = error.contains("/worktrees")
        && error.contains("No such file or directory")
        && [
            "could not open '",
            "could not create directory of '",
            "Invalid path '",
        ]
        .iter()
        .any(|said| error.contains(said));
    vanished
        || (error.contains("failed to read") && error.contains("/commondir"))
        || error.contains("could not find created worktree")
        || error.contains("gitfile does not point to a valid repository")
}

// Reserve the path ourselves so cleanup never removes a pre-existing directory.
fn reserve(path: &Path) -> io::Result<()> {
    fs::create_dir(path)
}

// A failed post-checkout hook can leave a fully registered worktree. Remove it
// through Git first; only remove our reserved directory if Git did not register it.
fn cleanup_failed_add(checkout: &Path, path: &Path) -> io::Result<()> {
    let removed = git_worktree(
        checkout,
        &[
            OsStr::new("remove"),
            OsStr::new("--force"),
            path.as_os_str(),
        ],
    );
    if removed.is_err() {
        let listed = git_worktree(checkout, &["list", "--porcelain", "-z"].map(OsStr::new))
            .map_err(|error| {
                io::Error::other(format!(
                    "cannot inspect worktree registrations after failed add: {error}"
                ))
            })?;
        let registered = listed
            .split('\0')
            .filter_map(|entry| entry.strip_prefix("worktree "))
            .any(|entry| Path::new(entry) == path);
        if registered {
            return removed.map(|_| ());
        }
    }
    if path.exists() {
        fs::remove_dir_all(path)?;
    }
    Ok(())
}
fn with_cleanup(error: io::Error, cleanup: io::Result<()>) -> io::Error {
    match cleanup {
        Ok(()) => error,
        Err(cleanup) => io::Error::other(format!("{error}; cleanup failed: {cleanup}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);
    impl Folder {
        /// A repository with one commit, in a folder of its own.
        fn repository(name: &str) -> (Self, PathBuf) {
            let root =
                std::env::temp_dir().join(format!("ahjo-worktrees-{name}-{}", std::process::id()));
            let checkout = root.join("checkout");
            fs::create_dir_all(&checkout).unwrap();
            for args in [
                &["init", "-q", "-b", "main"][..],
                &["config", "user.email", "test@example.invalid"],
                &["config", "user.name", "Test"],
                &["config", "maintenance.auto", "false"],
                &["commit", "-q", "--allow-empty", "-m", "base"],
            ] {
                git(&checkout, args).unwrap();
            }
            (Self(root), checkout)
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn fails(text: &str) -> io::Result<()> {
        Err(io::Error::other(text.to_owned()))
    }

    #[test]
    fn a_worktree_another_git_spoiled_is_made_again_and_any_other_failure_is_not() {
        let pruned = "git: Preparing worktree (detached HEAD e5acacf)\nfatal: could not open '/r/.git/worktrees/a/locked' for writing: No such file or directory";
        let (mut tries, mut cleared) = (0, 0);
        again_if_spoiled(
            || {
                tries += 1;
                if tries < 3 { fails(pruned) } else { Ok(()) }
            },
            || {
                cleared += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!((tries, cleared), (3, 2));

        let mut tries = 0;
        let error = again_if_spoiled(
            || {
                tries += 1;
                fails("git: fatal: invalid reference: gone")
            },
            || panic!("nothing to clear"),
        )
        .unwrap_err();
        assert_eq!(tries, 1, "{error}");

        // One that never comes right is said, in git's words.
        let mut tries = 0;
        let error = again_if_spoiled(
            || {
                tries += 1;
                fails(pruned)
            },
            || Ok(()),
        )
        .unwrap_err();
        assert_eq!(tries, 5);
        assert!(error.to_string().contains("could not open"), "{error}");
    }

    #[test]
    fn a_clearing_that_was_spoiled_is_tried_again_before_anything_is_added() {
        let spoiled = "git: fatal: failed to read .git/worktrees/b/commondir: Success";
        let steps = std::cell::RefCell::new(vec![]);
        again_if_spoiled(
            || {
                steps.borrow_mut().push("add");
                if steps.borrow().len() == 1 {
                    fails(spoiled)
                } else {
                    Ok(())
                }
            },
            || {
                steps.borrow_mut().push("clear");
                if steps.borrow().len() == 2 {
                    fails(spoiled)
                } else {
                    Ok(())
                }
            },
        )
        .unwrap();
        assert_eq!(*steps.borrow(), ["add", "clear", "clear", "add"]);
    }

    /// Each as git 2.56.1 said it beside a prune.
    #[test]
    fn every_way_git_says_a_record_vanished_is_known() {
        for said in [
            "could not open '/r/.git/worktrees/a/gitdir' for writing: No such file or directory",
            "could not open '/r/.git/worktrees/a/commondir' for writing: No such file or directory",
            "could not create directory of '.git/worktrees/a': No such file or directory",
            "Invalid path '/r/.git/worktrees': No such file or directory",
            "failed to read /r/.git/worktrees/b/commondir: Success",
        ] {
            assert!(spoiled(&format!("git: fatal: {said}")), "{said}");
        }
        for said in [
            "could not open '/r/.git/worktrees/a/gitdir' for writing: Permission denied",
            "'/r/worktrees/a' already exists",
            "invalid reference: refs/heads/gone",
        ] {
            assert!(!spoiled(&format!("git: fatal: {said}")), "{said}");
        }
    }

    /// Git's own words, so a git that says it otherwise fails here.
    #[test]
    fn a_record_that_stays_half_made_is_said_and_nothing_is_left() {
        let (root, checkout) = Folder::repository("half");
        let half = checkout.join(".git/worktrees/half");
        fs::create_dir_all(&half).unwrap();
        let gitdir = root.0.join("half/.git");
        fs::write(half.join("gitdir"), gitdir.to_str().unwrap()).unwrap();
        fs::write(half.join("commondir"), "").unwrap();
        let path = root.0.join("new");
        let error = add_worktree(&checkout, &path, &["--detach"], OsStr::new("HEAD")).unwrap_err();
        assert!(spoiled(&error.to_string()), "{error}");
        assert!(!path.exists());
    }

    #[test]
    fn a_folder_with_something_in_it_is_left_alone() {
        let (root, checkout) = Folder::repository("held");
        let path = root.0.join("held");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("work"), "mine").unwrap();
        let error = add_worktree(&checkout, &path, &["--detach"], OsStr::new("HEAD")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert_eq!(fs::read_to_string(path.join("work")).unwrap(), "mine");
    }

    /// Git runs this after it has made a worktree and before it lets go.
    #[cfg(unix)]
    fn after_checkout(checkout: &Path, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        let hook = checkout.join(".git/hooks/post-checkout");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_worktree_whose_record_is_pruned_under_git_is_made_again() {
        let (root, checkout) = Folder::repository("pruned");
        // The first time, the record goes and git's words are said.
        let record = checkout.join(".git/worktrees/new");
        after_checkout(
            &checkout,
            &format!(
                "echo >> '{0}/tries'\n[ $(wc -l < '{0}/tries') -gt 1 ] && exit 0\nrm -r '{1}'\necho \"fatal: could not open '{1}/locked' for writing: No such file or directory\" >&2\nexit 1",
                root.0.display(),
                record.display()
            ),
        );
        let path = root.0.join("new");
        add_worktree(&checkout, &path, &["--detach"], OsStr::new("HEAD")).unwrap();
        let tries = fs::read_to_string(root.0.join("tries")).unwrap();
        assert_eq!(tries.lines().count(), 2);
        assert_eq!(git(&path, ["status", "--porcelain"]).unwrap(), "");
    }

    #[cfg(unix)]
    #[test]
    fn worktrees_of_one_repository_are_made_one_at_a_time() {
        let (root, checkout) = Folder::repository("at-once");
        after_checkout(
            &checkout,
            &format!(
                "mkdir '{0}/making' || exit 1\nsleep 0.1\nrmdir '{0}/making'",
                root.0.display()
            ),
        );
        std::thread::scope(|scope| {
            for run in 0..4 {
                let (path, checkout) = (root.0.join(run.to_string()), &checkout);
                scope.spawn(move || {
                    add_worktree(checkout, &path, &["--detach"], OsStr::new("HEAD")).unwrap();
                });
            }
        });
    }
}
