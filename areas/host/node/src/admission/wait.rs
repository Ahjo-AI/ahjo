//! Asking and, while the answer is not yet, waiting. The waiting process
//! sleeps until the ledger says something may have come free, and looks at
//! the machine again now and then, since programs nobody admits come and go
//! without a word in the ledger.

use std::io;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::time::{Duration, Instant};

use ahjo_admission::{Answer, CardNeed, Limit, Needs, Refused, Shortfall};
use inotify::{Inotify, WatchMask};

use super::{Admission, Answered, Ask, Change, Done, Error, Ledger, Readings, files, words};

/// How a request ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// It has room, planned: this process holds it until it confirms or
    /// gives up the grant. A change is made, and is the job's.
    Granted,
    Refused(Shortfall, Refused),
    /// Of a change that was not to wait: why not now.
    NotYet(String),
    /// It needs the graphics card, which has failed again and again: why.
    CardFails(String),
    /// `stop` was heard while it waited, and the request was taken back.
    Stopped,
}

/// Reads the machine for a request that waits. A closure does, and
/// [`super::Reader`] is the one that asks the machine.
pub trait Reads {
    /// Called before each look, with no lock held; for the claims in the
    /// ledger that have room. Only what `asks` names is to be asked.
    fn read(&mut self, ledger: &Ledger, asks: Asks) -> Readings;

    /// The request is to wait for Windows' memory. Told once.
    fn windows_is_short(&mut self) {}
}

/// Each time starts a Windows program, and many may wait at once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AskWindows {
    /// Something else keeps the request waiting, whatever Windows has.
    No,
    /// What it answered a little before will do to go on waiting, but not to
    /// be given room.
    UnlessRecent,
    #[default]
    Anew,
}

/// Which programs a look asks, beside what it reads itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Asks {
    pub windows: AskWindows,
    /// Only where somebody needs it: one that hangs is to hold up nobody
    /// else.
    pub card: bool,
}

impl Asks {
    fn of(ledger: &Ledger, needs_card: bool, windows: AskWindows) -> Asks {
        let card = needs_card || uses_card(ledger);
        Asks { windows, card }
    }
}

impl<F: FnMut(&Ledger) -> Readings> Reads for F {
    fn read(&mut self, ledger: &Ledger, _: Asks) -> Readings {
        self(ledger)
    }
}

/// What waits, and what it is called when that is told.
struct Waits<'a> {
    claim: &'a str,
    program: &'a str,
    needs_card: bool,
    /// Windows' answer can refuse it, whatever else it waits for.
    always_asks_windows: bool,
    is_change: bool,
}

enum Woken {
    ToLook,
    Stopped,
}

/// The first pause between looks by readings of an earlier ledger, after one
/// look again at once. Each further one is twice as long.
const FIRST_PAUSE: Duration = Duration::from_millis(10);

impl Admission {
    /// Asks for room and waits until there is an answer, for as long as it
    /// takes. Something to read on `stop`, or its other end closed, ends the
    /// waiting.
    ///
    /// When grants end or begin between the reading and the look, the request
    /// may have to look again, at once and then after longer and longer
    /// pauses, up to its usual time between looks. It keeps its place, and
    /// what those readings show to be free is given all the same.
    ///
    /// After an error nothing may be started. The request, or the room it
    /// got, has been given back, or [`Admission::tell`] was told that it could
    /// not be: then it stays for as long as this process lives, and the
    /// caller is to end, or to call [`Admission::give_up`] until that says it
    /// has nothing to give up.
    pub fn wait(
        &self,
        ask: Ask,
        mut read: impl Reads,
        stop: Option<BorrowedFd>,
    ) -> Result<Outcome, Error> {
        // Watched before the first look, so no change after it is missed.
        let changes = Changes::of(self)?;
        let claim = ask.claim.clone();
        let program = ask.asker.program_name().to_owned();
        let needs_card = ask.needs.card.is_some();
        let always_asks_windows = ask.needs.windows > 0;
        let ledger = files::read(&self.folder)?;
        let readings = read.read(&ledger, Asks::of(&ledger, needs_card, AskWindows::Anew));
        let outcome = match self.ask(ask, &readings) {
            // Nothing was asked: a claim of this id is another request's.
            Err(error @ Error::Claim(_)) => return Err(error),
            asked => asked.and_then(|told| {
                let waits = Waits {
                    claim: &claim,
                    program: &program,
                    needs_card,
                    always_asks_windows,
                    is_change: false,
                };
                self.answered(waits, told, read, stop, changes)
            }),
        };
        if outcome.is_err()
            && let Err(why) = self.take_back(&claim)
        {
            (self.tell)(&format!(
                "What the claim {claim} asked for or got could not be given back: {why}"
            ));
        }
        outcome
    }

    /// Gives a job that has room other room. One for no more is made at once.
    /// For more, it `waits` like [`Admission::wait`], or else answers
    /// [`Outcome::NotYet`]; the job goes on meanwhile with what it had, and
    /// keeps that unless the outcome is [`Outcome::Granted`].
    ///
    /// After an error the change is taken back, or made: the figures are
    /// whole ones, so it may be asked for again.
    pub fn change_room(
        &self,
        change: Change,
        waits: bool,
        read: impl Reads,
        stop: Option<BorrowedFd>,
    ) -> Result<Outcome, Error> {
        let outcome = self.changed(&change, waits, read, stop);
        if outcome.is_err()
            && let Err(why) = self.withdraw(&change.claim)
        {
            (self.tell)(&format!(
                "The change of the claim {} could not be taken back: {why}",
                change.claim
            ));
        }
        outcome
    }

    fn changed(
        &self,
        change: &Change,
        waits: bool,
        mut read: impl Reads,
        stop: Option<BorrowedFd>,
    ) -> Result<Outcome, Error> {
        let mut changes = Changes::of(self)?;
        let last = Instant::now() + self.look_every;
        let mut pause = Duration::ZERO;
        loop {
            let ledger = files::read(&self.folder)?;
            let claim = change.claim.as_str();
            let needs = ledger.grant(claim).map(|grant| change.needs(&grant.needs));
            let is_no_more = |needs: &Needs| ledger.is_no_more(claim, needs);
            let is_no_more = needs.as_ref().is_some_and(is_no_more);
            // Less of the card needs no word from it.
            let needs_card = needs.is_some_and(|needs| !ledger.is_no_more_card(claim, &needs));
            // What gives room back is not to wait for Windows or the card.
            let readings = match is_no_more {
                true => Readings::default(),
                false => read.read(&ledger, Asks::of(&ledger, needs_card, AskWindows::Anew)),
            };
            let told = self.ask_change(change, waits, &readings)?;
            if waits {
                let waits = Waits {
                    claim: &change.claim,
                    program: words::THE_CHANGE,
                    needs_card,
                    always_asks_windows: true,
                    is_change: true,
                };
                return self.answered(waits, told, read, stop, changes);
            }
            let (short, behind_another) = match told.told.answer {
                Answer::Grant { .. } => return Ok(Outcome::Granted),
                Answer::Refuse(short, why) => return Ok(Outcome::Refused(short, why)),
                Answer::Wait {
                    short,
                    behind_another,
                } => (short, behind_another),
            };
            // By readings of an earlier ledger it is no answer yet.
            let left = last.saturating_duration_since(Instant::now());
            if !told.told.is_to_look_again || left.is_zero() {
                let why = told.told.reason.map_or(String::new(), |reason| {
                    words::why_it_waits(reason, &short, behind_another, true)
                });
                return Ok(Outcome::NotYet(why));
            }
            if let Woken::Stopped = changes.next(None, pause.min(left), stop)? {
                return Ok(Outcome::Stopped);
            }
            pause = (pause * 2).max(FIRST_PAUSE);
        }
    }

    fn answered(
        &self,
        waits: Waits,
        mut told: Done<Answered>,
        mut read: impl Reads,
        stop: Option<BorrowedFd>,
        mut changes: Changes,
    ) -> Result<Outcome, Error> {
        let Waits {
            claim,
            program,
            needs_card,
            always_asks_windows,
            is_change,
        } = waits;
        let most = self.look_every.min(self.repeat_every);
        let mut pause = Duration::ZERO;
        let mut has_told = false;
        let mut why_told = words::Told::default();
        loop {
            let asks_windows = match told.told.answer {
                Answer::Grant { .. } => return Ok(Outcome::Granted),
                Answer::Refuse(short, why) => return Ok(Outcome::Refused(short, why)),
                Answer::Wait {
                    short,
                    behind_another,
                } => {
                    let is_short = short.limit == Limit::WindowsFloor && short.available.is_some();
                    if is_short && !told.told.is_to_look_again && !has_told {
                        has_told = true;
                        read.windows_is_short();
                    }
                    if let Some(reason) = told.told.reason
                        && !told.told.is_to_look_again
                        && why_told.is_to_tell(reason, behind_another, Instant::now())
                    {
                        let why = words::why_it_waits(reason, &short, behind_another, is_change);
                        (self.tell)(&format!("{program} waits: {why}"));
                    }
                    let may_matter = always_asks_windows
                        || behind_another
                        || short.limit == Limit::WindowsFloor
                        || short.available.is_none();
                    match told.told.is_to_look_again {
                        _ if !may_matter => AskWindows::No,
                        true => AskWindows::Anew,
                        false => AskWindows::UnlessRecent,
                    }
                }
            };
            let woken = if told.told.is_to_look_again {
                let this = pause.min(most);
                pause = (this * 2).max(FIRST_PAUSE);
                changes.next(None, this, stop)?
            } else {
                pause = Duration::ZERO;
                changes.next(Some(told.freed), most, stop)?
            };
            if let Woken::Stopped = woken {
                match is_change {
                    true => self.withdraw(claim)?,
                    false => self.give_up(claim)?,
                }
                return Ok(Outcome::Stopped);
            }
            let ledger = files::read(&self.folder)?;
            let readings = read.read(&ledger, Asks::of(&ledger, needs_card, asks_windows));
            // While the user keeps all of the card, nobody waits for its
            // answer.
            let waits_for_it = needs_card && ledger.card_reserved != Some(CardNeed::Whole);
            if let Some(why) = readings.card_fails.as_ref().filter(|_| waits_for_it) {
                self.refuse_card(claim)?;
                return Ok(Outcome::CardFails(why.clone()));
            }
            told = self.look(claim, &readings)?;
        }
    }
}

/// Somebody in the ledger has the card or waits for it.
fn uses_card(ledger: &Ledger) -> bool {
    let granted = ledger.granted.iter().map(|grant| &grant.needs);
    let waiting = ledger.waiting.iter().map(|waiting| &waiting.needs);
    granted.chain(waiting).any(|needs| needs.card.is_some())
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

    /// Sleeps for `most`, or until the ledger's `freed` is no longer the one
    /// given; with none, whatever happens there.
    fn next(
        &mut self,
        freed: Option<u64>,
        most: Duration,
        stop: Option<BorrowedFd>,
    ) -> Result<Woken, Error> {
        let until = Instant::now() + most;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let is_time = left.is_zero()
                || match freed {
                    Some(freed) => files::read(&self.admission.folder)?.freed != freed,
                    None => false,
                };
            let watched = |fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            // A descriptor below zero is passed over.
            let ledger = freed.map_or(-1, |_| self.inotify.as_raw_fd());
            let stop = stop.map_or(-1, |stop| stop.as_raw_fd());
            let mut fds = [watched(ledger), watched(stop)];
            let left = match is_time {
                // To hear `stop`, however often it is time.
                true => 0,
                // Rounded up, so that it does not spin through the last
                // millisecond.
                false => left.as_millis().saturating_add(1).min(i32::MAX as u128) as i32,
            };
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
            if is_time {
                return Ok(Woken::ToLook);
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
