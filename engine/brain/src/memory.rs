//! Hands memory that was freed back to the system. glibc gives each thread a
//! pool of its own and keeps in it what is freed there: with 300,000 pages
//! that comes to more than 100 MB which nothing uses.

use std::sync::LazyLock;
use std::sync::mpsc::{self, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

/// How long no work has ended before it is done, and the longest that work
/// which never pauses puts it off. It takes some milliseconds, seldom some
/// hundred, in which a search may wait for memory.
const QUIET: Duration = Duration::from_secs(2);
const LONGEST: Duration = Duration::from_secs(10);

/// Work that may leave much memory behind. Hold one while it runs: its end
/// is what counts.
pub struct Busy;

impl Drop for Busy {
    fn drop(&mut self) {
        // One for the process, as the pools are; it sleeps while nothing is
        // done.
        static ENDED: LazyLock<SyncSender<()>> = LazyLock::new(|| {
            let (tell, told) = mpsc::sync_channel(1);
            thread::spawn(move || {
                while told.recv().is_ok() {
                    let began = Instant::now();
                    while began.elapsed() < LONGEST && told.recv_timeout(QUIET).is_ok() {}
                    hand_back();
                }
            });
            tell
        });
        // Full: it is told already.
        let _ = ENDED.try_send(());
    }
}

/// Hands it back now, before something that needs much.
pub fn hand_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: it may be called at any time, from any thread.
    unsafe {
        libc::malloc_trim(0);
    }
}
