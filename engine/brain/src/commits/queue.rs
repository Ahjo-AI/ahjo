//! Those in this program who wait to commit, in the order they came. The lock
//! on the turn has no order: with many waiting, one could lose it to later
//! ones until its time was up.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

#[derive(Default)]
struct Queues {
    /// Who waits or commits, by the committer's folder, the first in front.
    of: HashMap<PathBuf, VecDeque<u64>>,
    /// How many ever came.
    came: u64,
}

static QUEUES: LazyLock<Mutex<Queues>> = LazyLock::new(Mutex::default);
static MOVED: Condvar = Condvar::new();

fn queues() -> MutexGuard<'static, Queues> {
    QUEUES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A place in the queue of one folder, left when dropped.
pub struct Place {
    dir: PathBuf,
    number: u64,
}

impl Place {
    /// Waits until all who came before have left; none when `deadline` comes
    /// first.
    pub fn first(dir: &Path, deadline: Instant) -> Option<Place> {
        let mut queues = queues();
        queues.came += 1;
        let number = queues.came;
        (queues.of.entry(dir.to_owned()).or_default()).push_back(number);
        let place = Place {
            dir: dir.to_owned(),
            number,
        };
        while queues.of[dir].front() != Some(&number) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                // Leaving the queue takes its lock.
                drop(queues);
                return None;
            }
            (queues, _) =
                (MOVED.wait_timeout(queues, left)).unwrap_or_else(PoisonError::into_inner);
        }
        drop(queues);
        Some(place)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut queues = queues();
        if let Some(queue) = queues.of.get_mut(&self.dir) {
            queue.retain(|number| *number != self.number);
            if queue.is_empty() {
                queues.of.remove(&self.dir);
            }
        }
        drop(queues);
        MOVED.notify_all();
    }
}

/// How many wait or commit in the folder `dir`.
#[cfg(test)]
pub fn in_line(dir: &Path) -> usize {
    queues().of.get(dir).map_or(0, VecDeque::len)
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::Duration;

    use super::*;

    #[test]
    fn those_who_wait_go_in_the_order_they_came() {
        let dir = Path::new("a folder of this test's own");
        let later = Instant::now() + Duration::from_secs(60);
        let first = Place::first(dir, later).unwrap();
        // One whose time is up leaves, and holds up nobody.
        assert!(Place::first(dir, Instant::now()).is_none());
        // Another folder's queue is its own.
        drop(Place::first(Path::new("another"), Instant::now()).unwrap());
        let went = Mutex::new(Vec::new());
        thread::scope(|all| {
            for who in 0..8 {
                let went = &went;
                all.spawn(move || {
                    let _place = Place::first(dir, later).unwrap();
                    went.lock().unwrap().push(who);
                });
                while queues().of[dir].len() < who + 2 {
                    thread::yield_now();
                }
            }
            drop(first);
        });
        assert_eq!(went.into_inner().unwrap(), [0, 1, 2, 3, 4, 5, 6, 7]);
        assert!(!queues().of.contains_key(dir));
    }
}
