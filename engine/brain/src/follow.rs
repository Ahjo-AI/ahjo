//! The thread that keeps the index as the files are. The file system's
//! events wake it, so a search need not look through the folder.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use ahjo_core::Error;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use crate::folder::Folder;
use crate::index::{Db, Writer};

/// How long a burst of changes has to be over before it is followed, and the
/// longest one that never ends has to wait.
const SETTLE: Duration = Duration::from_millis(100);
const LONGEST: Duration = Duration::from_millis(500);
/// How often the folder is looked through all the same, as events may be
/// lost, and how often where there are none.
const LOOK: Duration = Duration::from_secs(600);
const LOOK_UNWATCHED: Duration = Duration::from_secs(60);

/// How soon a page that did not read is tried again.
const AGAIN: Duration = Duration::from_secs(1);

enum Wake {
    Changed,
    /// This index could not be used.
    Lost(Arc<Db>),
    /// Follow at once, and answer.
    Now(Sender<()>),
    Stop,
}

pub struct Follower {
    wake: Sender<Wake>,
    is_stopped: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Follower {
    pub fn start(folder: Arc<Folder>, writer: Writer) -> Follower {
        let (wake, woken) = mpsc::channel();
        // Before the first look, so no change falls between the two.
        let watcher = watch(&folder.root, wake.clone());
        let look = match &watcher {
            Ok(_) => LOOK,
            Err(error) => {
                eprintln!(
                    "ahjo: changes to the pages in {} are not heard ({error}); searches \
                     follow them once a minute",
                    folder.root.display()
                );
                LOOK_UNWATCHED
            }
        };
        let is_stopped = writer.is_stopped.clone();
        let thread = thread::spawn(move || {
            let _watcher = watcher;
            run(&folder, writer, &woken, look);
        });
        Follower {
            wake,
            is_stopped,
            thread: Some(thread),
        }
    }

    pub fn catch_up(&self) {
        let (done, wait) = mpsc::channel();
        if self.wake.send(Wake::Now(done)).is_ok() {
            let _ = wait.recv();
        }
    }

    /// The failure of a search in `db`, as its caller hears it. An index that
    /// is damaged or gone is made again.
    pub fn told(&self, db: &Arc<Db>, failed: rusqlite::Error) -> Error {
        if !db.is_lost(&failed) {
            return Error::new("index_failed", format!("the search failed: {failed}"));
        }
        let _ = self.wake.send(Wake::Lost(db.clone()));
        let message =
            "the search index was damaged or deleted and is being made again; search again";
        Error::new("index_failed", message)
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        self.is_stopped.store(true, Ordering::Relaxed);
        let _ = self.wake.send(Wake::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(folder: &Folder, mut writer: Writer, woken: &Receiver<Wake>, look: Duration) {
    let mut waiting: Vec<Sender<()>> = Vec::new();
    loop {
        let mut is_all = true;
        match folder.now() {
            Ok(now) => is_all = writer.follow(&folder.root, &now),
            Err(error) => eprintln!("ahjo: {}", error.message),
        }
        for done in waiting.drain(..) {
            let _ = done.send(());
        }
        let mut next = match woken.recv_timeout(if is_all { look } else { AGAIN }) {
            Ok(wake) => Some(wake),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let began = Instant::now();
        while let Some(wake) = next {
            match wake {
                Wake::Stop => return,
                Wake::Lost(db) => writer.lost(&db),
                Wake::Changed => {}
                Wake::Now(done) => {
                    waiting.push(done);
                    break;
                }
            }
            if began.elapsed() > LONGEST {
                break;
            }
            next = woken.recv_timeout(SETTLE).ok();
        }
    }
}

fn watch(root: &Path, wake: Sender<Wake>) -> notify::Result<RecommendedWatcher> {
    // The events name real paths.
    let root = root.canonicalize().map_err(notify::Error::io)?;
    let here = root.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let is_change = match event {
            // Reading the files is an event too.
            Ok(event) if event.kind.is_access() => false,
            Ok(event) => event.need_rescan() || event.paths.iter().any(|path| is_ours(&here, path)),
            // Events may have been lost.
            Err(_) => true,
        };
        if is_change {
            let _ = wake.send(Wake::Changed);
        }
    })?;
    watcher.watch(&root, RecursiveMode::Recursive)?;
    Ok(watcher)
}

/// Whether the file at `path` may be a page's or the policy's: Git's own
/// files, and others that a dot hides, are not.
fn is_ours(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root).map_or(true, |inside| {
        !(inside.components()).any(|part| part.as_os_str().to_string_lossy().starts_with('.'))
    })
}
