//! Asking and, while the answer is not yet, waiting. The waiting process
//! sleeps until the ledger says something may have come free, and looks at
//! the machine again now and then, since programs nobody admits come and go
//! without a word in the ledger.

use std::io;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::time::Instant;

use ahjo_admission::{Answer, Shortfall};
use inotify::{Inotify, WatchMask};

use super::{Admission, Ask, Error, Ledger, Readings, files};

/// How a request ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// It has room, planned: this process holds it until it confirms or
    /// gives up the grant.
    Granted,
    Refused(Shortfall),
    /// `stop` was heard while it waited, and the request was taken back.
    Stopped,
}

enum Woken {
    ToLook,
    Stopped,
}

impl Admission {
    /// Asks for room and waits until there is an answer, for as long as it
    /// takes. `read` reads the machine for the claims that have room; it is
    /// called before each look, with no lock held. Something to read on
    /// `stop`, or its other end closed, ends the waiting.
    pub fn wait(
        &self,
        ask: Ask,
        mut read: impl FnMut(&Ledger) -> Readings,
        stop: Option<BorrowedFd>,
    ) -> Result<Outcome, Error> {
        // Watched before the first look, so no change after it is missed.
        let mut changes = Changes::of(self)?;
        let claim = ask.claim.clone();
        let readings = read(&files::read(&self.folder)?);
        let mut told = self.ask(ask, &readings)?;
        loop {
            match told.answer {
                Answer::Grant { .. } => return Ok(Outcome::Granted),
                Answer::Refuse(short) => return Ok(Outcome::Refused(short)),
                Answer::Wait { .. } => {}
            }
            if let Woken::Stopped = changes.next(told.freed, stop)? {
                self.give_up(&claim)?;
                return Ok(Outcome::Stopped);
            }
            let readings = read(&files::read(&self.folder)?);
            told = self.look(&claim, &readings)?;
        }
    }
}

struct Changes<'a> {
    admission: &'a Admission,
    inotify: Inotify,
}

impl Changes<'_> {
    fn of(admission: &Admission) -> Result<Changes<'_>, Error> {
        let watch = || -> io::Result<Inotify> {
            let inotify = Inotify::init()?;
            let mask = WatchMask::MOVED_TO | WatchMask::ONLYDIR;
            inotify.watches().add(&admission.folder, mask)?;
            Ok(inotify)
        };
        match watch() {
            Ok(inotify) => Ok(Changes { admission, inotify }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Err(Error::NoLedger(admission.folder.join(files::LEDGER)))
            }
            Err(error) => Err(failed(error)),
        }
    }

    /// Sleeps until the ledger's `freed` is no longer what it was, or it is
    /// time to look or to repeat the request.
    fn next(&mut self, freed: u64, stop: Option<BorrowedFd>) -> Result<Woken, Error> {
        let most = self.admission.look_every.min(self.admission.repeat_every);
        let until = Instant::now() + most;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || files::read(&self.admission.folder)?.freed != freed {
                return Ok(Woken::ToLook);
            }
            let watched = |fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            // A descriptor below zero is passed over.
            let stop = stop.map_or(-1, |stop| stop.as_raw_fd());
            let mut fds = [watched(self.inotify.as_raw_fd()), watched(stop)];
            // Rounded up, so that it does not spin through the last
            // millisecond.
            let left = left.as_millis().saturating_add(1).min(i32::MAX as u128) as i32;
            // SAFETY: `fds` is an array of the two, both open here.
            if unsafe { libc::poll(fds.as_mut_ptr(), 2, left) } < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(failed(error));
            }
            if fds[1].revents != 0 {
                return Ok(Woken::Stopped);
            }
            if fds[0].revents != 0 {
                // Which changes they were is told by the ledger itself.
                match self.inotify.read_events(&mut [0; 4096]) {
                    Ok(_) => {}
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => return Err(failed(error)),
                }
            }
        }
    }
}

fn failed(error: io::Error) -> Error {
    Error::Failed(format!("Host's ledger cannot be watched: {error}"))
}
