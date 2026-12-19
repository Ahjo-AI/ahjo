//! The thread that keeps the index as the files are. The file system's
//! events wake it, so a search need not look at the files.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use ahjo_core::Error;

use crate::folder::{Folder, Moment};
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
    /// Keeps the index of `writer`, and tells `tell` each time how the files
    /// are.
    pub fn start(
        folder: Arc<Folder>,
        writer: Writer,
        tell: impl Fn(&Arc<Moment>) + Send + 'static,
    ) -> Follower {
        let (wake, woken) = mpsc::channel();
        let changed = wake.clone();
        let listener = folder.listen(move || {
            let _ = changed.send(Wake::Changed);
        });
        let look = match &listener {
            Some(_) => LOOK,
            None => {
                let root = folder.root.display();
                eprintln!("ahjo: searches follow changes to the pages in {root} once a minute");
                LOOK_UNWATCHED
            }
        };
        let is_stopped = writer.is_stopped.clone();
        let thread = thread::spawn(move || {
            let _listener = listener;
            run(&folder, writer, &woken, look, &tell);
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

fn run(
    folder: &Folder,
    mut writer: Writer,
    woken: &Receiver<Wake>,
    look: Duration,
    tell: &dyn Fn(&Arc<Moment>),
) {
    let mut waiting: Vec<Sender<()>> = Vec::new();
    loop {
        let mut is_all = true;
        match folder.now() {
            Ok(now) => {
                is_all = writer.follow(&folder.root, &now);
                tell(&now);
            }
            Err(error) => eprintln!("ahjo: {}", error.message),
        }
        for done in waiting.drain(..) {
            let _ = done.send(());
        }
        writer.refresh_words();
        let mut next = match woken.recv_timeout(if is_all { look } else { AGAIN }) {
            Ok(wake) => Some(wake),
            Err(RecvTimeoutError::Timeout) => {
                if is_all && let Err(error) = folder.look() {
                    eprintln!("ahjo: {}", error.message);
                }
                None
            }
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
