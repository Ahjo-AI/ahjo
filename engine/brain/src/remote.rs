//! The brain's commits on their way to the user's remote.
//!
//! A commit never waits for the network: the journal says which commit is to
//! be pushed ([`commits::due`]), and one thread pushes it. The thread changes
//! no page, index or HEAD, and holds no turn, so commits go on beside it. What
//! it could not push is kept in a file until a push succeeds, and shown.
//!
//! A remote that has commits this clone lacks is not merged by itself: the
//! user asks for that ([`crate::Brain::pull`]).

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use ahjo_core::Error;
use serde::{Deserialize, Serialize};

use crate::commits::git::{Repo, failed, line};
use crate::commits::{self, Branch};

/// How soon a push that met no answer is tried again, and the longest that
/// the doubled waits become.
const SOON: Duration = Duration::from_secs(10);
const LONGEST: Duration = Duration::from_secs(600);
/// How often it is looked whether what a push was refused for has changed.
/// That asks no remote.
const LOOK: Duration = Duration::from_secs(30);
/// A push or a fetch that takes longer is ended.
const PATIENCE: Duration = Duration::from_secs(120);

/// How long an ended Git has to put away its locks.
#[cfg(unix)]
const GRACE: Duration = Duration::from_secs(5);

/// How old a lock is that is told of. No push or fetch of the brain's own has
/// one for so long.
const STAYS: Duration = Duration::from_secs(180);

/// How old a maintenance lock is that is told of: Git itself takes one of
/// its garbage collection's for a dead one's then.
const MAINTAINS: Duration = Duration::from_secs(12 * 60 * 60);

/// A commit that is not on the remote.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Unpushed {
    pub commit: String,
    /// What Git said, or what is missing.
    pub why: String,
    /// When a push first failed since the last that succeeded.
    pub since: SystemTime,
    /// The remote has commits that this clone lacks: brain pull brings them.
    pub is_behind: bool,
    /// What it was refused for: not tried again while this is so.
    refused: Option<Refused>,
}

impl Unpushed {
    /// Since when, such as 2026-12-19T05:30:00Z.
    pub fn since(&self) -> String {
        written(self.since)
    }

    /// All of it in a line.
    pub fn told(&self) -> String {
        format!("not pushed since {}: {}", self.since(), self.why)
    }
}

/// Such as 2026-12-19T05:30:00Z.
fn written(time: SystemTime) -> String {
    jiff::Timestamp::try_from(time)
        .map(|time| time.strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_default()
}

/// Since when `lock` is there, if that is longer than `long`.
fn stands(lock: &Path, long: Duration) -> Option<SystemTime> {
    let since = fs::metadata(lock).and_then(|lock| lock.modified()).ok()?;
    (since.elapsed().ok()? > long).then_some(since)
}

/// Whether a process that this one may look at has `file` open, as Git has a
/// lock it holds.
#[cfg(target_os = "linux")]
fn is_open(file: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(file) = fs::metadata(file) else {
        return false;
    };
    let within = |dir: PathBuf| fs::read_dir(dir).into_iter().flatten().flatten();
    within("/proc".into())
        .flat_map(|process| within(process.path().join("fd")))
        .filter_map(|open| fs::metadata(open.path()).ok())
        .any(|open| (open.dev(), open.ino()) == (file.dev(), file.ino()))
}

/// Not known here; its age has to do.
#[cfg(not(target_os = "linux"))]
fn is_open(_: &Path) -> bool {
    false
}

/// What a refusal hangs on.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
struct Refused {
    commit: String,
    /// Where the remote's branch was last seen.
    theirs: Option<String>,
    branch: Option<Branch>,
    address: Option<String>,
}

enum Wake {
    Due,
    /// Try at once, also what was refused, and answer.
    Now(Sender<()>),
    Stop,
}

pub struct Remote {
    wake: Sender<Wake>,
    is_stopped: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
    unpushed: Arc<Mutex<Option<Unpushed>>>,
    asking: Arc<Mutex<()>>,
    locks: Arc<Mutex<Locks>>,
}

/// The locks of Git's that a killed one leaves and nothing else tells of.
#[derive(Default)]
struct Locks {
    upstream: Option<PathBuf>,
    maintenance: Option<PathBuf>,
}

impl Remote {
    /// Goes on with what an earlier run left unpushed.
    pub fn start(pages: &Path) -> Remote {
        let (wake, woken) = mpsc::channel();
        let left = commits::home(pages).and_then(|dir| read(&dir.join(FILE)));
        let unpushed = Arc::new(Mutex::new(left));
        let is_stopped = Arc::new(AtomicBool::new(false));
        let asking = Arc::new(Mutex::new(()));
        let locks = Arc::default();
        let pusher = Pusher {
            asking: asking.clone(),
            pages: pages.to_owned(),
            is_stopped: is_stopped.clone(),
            unpushed: unpushed.clone(),
            locks: Arc::clone(&locks),
        };
        let thread = thread::spawn(move || pusher.run(&woken));
        Remote {
            wake,
            is_stopped,
            thread: Some(thread),
            unpushed,
            asking,
            locks,
        }
    }

    /// Ends what the remote is asked, and asks it nothing more. What is not
    /// pushed yet is the next server's to push.
    pub fn close(&self) {
        self.is_stopped.store(true, Ordering::Relaxed);
        let _ = self.wake.send(Wake::Stop);
    }

    pub fn is_closed(&self) -> bool {
        self.is_stopped.load(Ordering::Relaxed)
    }

    /// Git's lock on the remote's branch here, when it has stayed so long that
    /// whoever took it must be gone. It is not removed: that is not certain.
    pub fn stuck_lock(&self) -> Option<String> {
        let locks = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
        let lock = locks.upstream.as_ref()?;
        let since = written(stands(lock, STAYS)?);
        Some(format!(
            "Git's lock {} has been there since {since}: while it is, brain pull fails. When no \
             Git command runs there, delete it",
            lock.display()
        ))
    }

    /// Git's maintenance lock, when it has stayed so long that whoever took it
    /// must be gone, and nobody has it open. Git says nothing of it.
    pub fn stuck_maintenance(&self) -> Option<String> {
        let locks = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
        let lock = locks.maintenance.as_ref()?;
        let since = written(stands(lock, MAINTAINS).filter(|_| !is_open(lock))?);
        Some(format!(
            "Git's maintenance lock {} has been there since {since}: while it is, Git does not \
             pack the brain's history, and gets slower. Nothing is lost. When no Git command runs \
             there, delete it, and the next commit packs it",
            lock.display()
        ))
    }

    /// A commit was made. Nobody waits for its push.
    pub fn push(&self) {
        let _ = self.wake.send(Wake::Due);
    }

    /// Pushes what is due, and returns once that is done or failed.
    pub fn push_now(&self) {
        let (done, wait) = mpsc::channel();
        if self.wake.send(Wake::Now(done)).is_ok() {
            let _ = wait.recv();
        }
    }

    /// Waits until the remote is not asked, and while this is held it is not:
    /// of two fetches at once, Git refuses one.
    pub fn quiet(&self) -> MutexGuard<'_, ()> {
        self.asking.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What is not on the remote though a push was tried.
    pub fn unpushed(&self) -> Option<Unpushed> {
        (self.unpushed.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.close();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

const FILE: &str = "unpushed";

pub struct Pusher {
    pages: PathBuf,
    is_stopped: Arc<AtomicBool>,
    unpushed: Arc<Mutex<Option<Unpushed>>>,
    /// Held while the remote is asked.
    asking: Arc<Mutex<()>>,
    /// Where Git puts its lock on what a pull fetches.
    locks: Arc<Mutex<Locks>>,
}

/// How a push ended.
enum Ended {
    Pushed,
    /// The remote, or Git before it asked, said no.
    Refused(String),
    /// The remote has commits this clone lacks.
    Behind,
    /// There was no answer, or none that says which.
    Failed(String),
}

impl Pusher {
    /// One push on the caller's own thread, for a test to pause.
    #[cfg(test)]
    pub fn once(pages: &Path) -> Option<Unpushed> {
        let pusher = Pusher {
            pages: pages.to_owned(),
            is_stopped: Arc::default(),
            unpushed: Arc::default(),
            asking: Arc::default(),
            locks: Arc::default(),
        };
        pusher.push(true);
        pusher.held()
    }

    fn run(&self, woken: &Receiver<Wake>) {
        let mut pause = SOON;
        let mut is_asked = false;
        loop {
            let next = self.push(is_asked);
            is_asked = false;
            let wake = match next {
                None => {
                    pause = SOON;
                    woken.recv().map_err(|_| RecvTimeoutError::Disconnected)
                }
                Some(Next::Look) => {
                    pause = SOON;
                    woken.recv_timeout(LOOK)
                }
                Some(Next::Again) => {
                    let wake = woken.recv_timeout(pause);
                    pause = (pause * 2).min(LONGEST);
                    wake
                }
            };
            match wake {
                Ok(Wake::Due) | Err(RecvTimeoutError::Timeout) => {}
                Ok(Wake::Now(done)) => {
                    self.push(true);
                    let _ = done.send(());
                    pause = SOON;
                    is_asked = false;
                }
                Ok(Wake::Stop) | Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    /// Pushes what is due, and says what is left to do; none when all is
    /// pushed.
    fn push(&self, is_asked: bool) -> Option<Next> {
        let _asking = self.asking.lock().unwrap_or_else(PoisonError::into_inner);
        match self.try_push(is_asked) {
            Ok(next) => next,
            // Git itself does not run, or the repository does not read.
            Err(error) => {
                self.keep(String::new(), error.message, false, None);
                Some(Next::Again)
            }
        }
    }

    fn try_push(&self, is_asked: bool) -> Result<Option<Next>, Error> {
        let Some(repo) = Repo::of(&self.pages)? else {
            return Ok(None);
        };
        self.watch(Locks {
            upstream: repo.lock_on_upstream()?,
            maintenance: Some(repo.lock_on_maintenance()?),
        });
        // The journal as it was while HEAD stood there: read apart, HEAD could
        // hold a commit that the journal read does not know of.
        let mut head = repo.commit("HEAD")?;
        let due = loop {
            let due = commits::due(&repo)?;
            commits::at("due is read");
            let now = repo.commit("HEAD")?;
            if now == head {
                break due;
            }
            head = now;
        };
        let Some(due) = due else {
            return Ok(None);
        };
        if line(repo.git().arg("remote"))?.is_empty() {
            self.settled();
            return Ok(None);
        }
        let branch = Branch::of(&repo)?;
        let Some(branch) = branch else {
            let why = "the branch has no branch on a remote to go to; git push -u names one";
            self.keep(due.commit, why.into(), false, None);
            return Ok(Some(Next::Look));
        };
        let (due, is_local_since) = (due.commit, due.is_local_since);
        let theirs = match &branch.tracking {
            Some(tracking) => repo.commit(tracking)?,
            None => None,
        };
        // Merged or rebased by the user since, it is HEAD that has both.
        let head = head.unwrap_or_else(|| due.clone());
        let commit = match &theirs {
            Some(theirs) if !repo.is_in(theirs, &due)? && repo.is_in(theirs, &head)? => head,
            _ if repo.is_in(&due, &head)? => due.clone(),
            _ => head,
        };
        if let Some(theirs) = &theirs
            && repo.is_in(&commit, theirs)?
        {
            self.settled();
            return Ok(None);
        }
        if commit != due && is_local_since {
            let why = "it was merged or rebased, and among it is a commit that was asked not to be \
                       pushed; brain pull pushes all";
            self.keep(commit, why.into(), false, None);
            return Ok(Some(Next::Look));
        }
        let address = line(
            repo.git()
                .args(["remote", "get-url", "--push", &branch.remote]),
        )
        .ok();
        let mut refused = Refused {
            commit: commit.clone(),
            theirs: theirs.clone(),
            branch: Some(branch.clone()),
            address,
        };
        let before = self.held();
        if !is_asked && before.and_then(|it| it.refused).as_ref() == Some(&refused) {
            return Ok(Some(Next::Look));
        }
        commits::at("to push");
        let ended = self.git_push(&repo, &branch, &commit)?;
        commits::at("pushed");
        Ok(match ended {
            Ended::Pushed => {
                self.settled();
                None
            }
            Ended::Refused(why) => {
                self.keep(commit, why, false, Some(refused));
                Some(Next::Look)
            }
            Ended::Behind => {
                let fetched = self.ask(fetch(&repo, &branch.remote));
                commits::at("fetched after");
                if let Some(tracking) = &branch.tracking {
                    refused.theirs = repo.commit(tracking)?;
                }
                let mut why = String::from(
                    "the remote has commits that this machine does not; run brain pull",
                );
                let failure = match fetched {
                    Ok(said) => said.failure(),
                    Err(error) => Some(error.message),
                };
                match failure {
                    None => {
                        self.keep(commit, why, true, Some(refused));
                        Some(Next::Look)
                    }
                    Some(said) => {
                        why.push_str(&format!(" (they could not be fetched: {said})"));
                        self.keep(commit, why, true, None);
                        Some(Next::Again)
                    }
                }
            }
            Ended::Failed(why) => {
                self.keep(commit, why, false, None);
                Some(Next::Again)
            }
        })
    }

    fn git_push(&self, repo: &Repo, branch: &Branch, commit: &str) -> Result<Ended, Error> {
        let mut git = quiet(repo);
        git.args(["push", "--porcelain", &branch.remote])
            .arg(format!("{commit}:{}", branch.theirs));
        let said = self.ask(git)?;
        if said.status.is_some_and(|status| status.success()) {
            return Ok(Ended::Pushed);
        }
        // `!`, a tab, what was to go where, a tab, and why in brackets.
        let refused = (said.out.lines())
            .find_map(|line| line.strip_prefix("!\t"))
            .and_then(|line| line.split('\t').nth(1));
        Ok(match refused {
            Some(why) if why.contains("fetch first") || why.contains("non-fast-forward") => {
                Ended::Behind
            }
            Some(why) => Ended::Refused(format!("{why} {}", said.err.trim()).trim().to_owned()),
            None => Ended::Failed(said.failure().unwrap_or_default()),
        })
    }

    /// What `git` said, once it ended, or was ended for taking too long or
    /// because the brain is closed.
    fn ask(&self, git: Command) -> Result<Said, Error> {
        run(git, || self.is_stopped.load(Ordering::Relaxed))
    }

    fn held(&self) -> Option<Unpushed> {
        (self.unpushed.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn keep(&self, commit: String, why: String, is_behind: bool, refused: Option<Refused>) {
        // Ended with the server, it did not fail.
        if self.is_stopped.load(Ordering::Relaxed) {
            return;
        }
        let since = (self.held()).map_or_else(SystemTime::now, |before| before.since);
        self.set(Some(Unpushed {
            commit,
            why,
            since,
            is_behind,
            refused,
        }));
    }

    fn watch(&self, locks: Locks) {
        *self.locks.lock().unwrap_or_else(PoisonError::into_inner) = locks;
    }

    fn settled(&self) {
        self.set(None);
    }

    fn set(&self, now: Option<Unpushed>) {
        let mut held = (self.unpushed.lock()).unwrap_or_else(PoisonError::into_inner);
        if *held == now {
            return;
        }
        if let Some(dir) = commits::home(&self.pages) {
            let written = match &now {
                Some(now) => commits::replace(&dir.join(FILE), now),
                None => commits::remove(&dir.join(FILE)),
            };
            if let Err(error) = written {
                eprintln!("ahjo: {}: {error}", dir.join(FILE).display());
            }
        }
        if let Some(now) = &now
            && held.as_ref().is_none_or(|before| before.why != now.why)
        {
            eprintln!("ahjo: the brain's commits are not pushed: {}", now.why);
        }
        *held = now;
    }
}

/// When the thread goes on by itself.
enum Next {
    /// After a pause that grows.
    Again,
    /// Once what it hangs on has changed.
    Look,
}

/// What an ended command printed. No status is one that was ended.
pub struct Said {
    status: Option<ExitStatus>,
    /// Ended because it was over, and not for its time.
    is_over: bool,
    out: String,
    err: String,
}

impl Said {
    /// Why it failed; none when it did not.
    pub fn failure(self) -> Option<String> {
        match self.status {
            Some(status) if status.success() => None,
            Some(status) if self.err.trim().is_empty() => Some(format!("git ended with {status}")),
            Some(_) => Some(self.err.trim().to_owned()),
            None if self.is_over => Some("the brain's server stopped meanwhile".to_owned()),
            None => Some(format!("there was no answer in {} s", PATIENCE.as_secs())),
        }
    }
}

/// Git that asks nobody anything, and says why it was refused in English.
fn quiet(repo: &Repo) -> Command {
    let mut git = repo.git();
    git.env("LC_ALL", "C");
    let is_set = std::env::var_os("GIT_SSH_COMMAND").is_some()
        || std::env::var_os("GIT_SSH").is_some()
        || line(repo.git().args(["config", "core.sshCommand"])).is_ok();
    if !is_set {
        git.env("GIT_SSH_COMMAND", "ssh -oBatchMode=yes");
    }
    git
}

pub fn fetch(repo: &Repo, remote: &str) -> Command {
    let mut git = quiet(repo);
    git.args(["fetch", "--quiet", remote]);
    git
}

/// Runs `git` to its end, or ends it when it takes too long or `is_over`.
pub fn run(mut git: Command, is_over: impl Fn() -> bool) -> Result<Said, Error> {
    let error = |error: io::Error| failed(format!("git did not run: {error}"));
    let mut child = (git.stdout(Stdio::piped()).stderr(Stdio::piped()))
        .spawn()
        .map_err(error)?;
    // What it started may hold these open after it is ended, so they are
    // read beside it and waited for only when it ended by itself.
    let (out, err) = (
        read_beside(child.stdout.take()),
        read_beside(child.stderr.take()),
    );
    let began = Instant::now();
    let mut pause = Duration::from_millis(2);
    let (status, is_over) = loop {
        if let Some(status) = child.try_wait().map_err(error)? {
            break (Some(status), false);
        }
        let is_over = is_over();
        if is_over || began.elapsed() > PATIENCE {
            end(&mut child);
            break (None, is_over);
        }
        thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(100));
    };
    let text = |from: Receiver<String>| {
        (from.recv_timeout(Duration::from_secs(status.map_or(0, |_| 5)))).unwrap_or_default()
    };
    Ok(Said {
        status,
        is_over,
        out: text(out),
        err: text(err),
    })
}

/// Asks a running Git to end, so that it takes its locks with it: with one that
/// a killed Git leaves on the remote's branch here, no push is seen to arrive
/// and every fetch fails. One that does not end is killed.
fn end(child: &mut Child) {
    #[cfg(unix)]
    {
        // Not waited for yet, so the number is still its own.
        // SAFETY: it only sends a signal.
        unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
        let asked = Instant::now();
        while asked.elapsed() < GRACE {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn read_beside(from: Option<impl Read + Send + 'static>) -> Receiver<String> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let mut all = Vec::new();
        if let Some(mut from) = from {
            let _ = from.read_to_end(&mut all);
        }
        let _ = send.send(String::from_utf8_lossy(&all).into_owned());
    });
    receive
}

fn read(file: &Path) -> Option<Unpushed> {
    serde_json::from_slice(&fs::read(file).ok()?).ok()
}
