//! Telling the user of clients the connectors' door has not seen before:
//! those that come close together in one notice, not one each.
//!
//! The first is told [`FIRST_WAITS`] after it came, with those that came
//! meanwhile. Those that come later in the same [`TOGETHER`] are told in one
//! more notice when it ends. So a stolen credential's client is told within a
//! minute when nothing else is new, and a run of new names never sends more
//! than two notices in that time.
//!
//! A client is known from its first message, so one that waits to be told is
//! kept in [`UNTOLD`] until its notice has gone: a node that stops meanwhile
//! tells it when it starts again. A notice that fails is tried again until it
//! goes, however long that takes: after [`FIRST_WAITS`], then twice as long
//! each time, up to [`LONGEST_WAIT`].

use std::collections::HashSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::Instant;

/// The clients not told yet, a line of JSON each, in the node's dir. Files
/// withholds it from chats: a chat that emptied it would go untold.
pub const UNTOLD: &str = "connector-clients-untold";

const FIRST_WAITS: Duration = Duration::from_secs(60);
const TOGETHER: Duration = Duration::from_secs(600);
/// The longest between two tries of a notice that keeps failing.
const LONGEST_WAIT: Duration = Duration::from_secs(3600);
/// The most clients one notice names.
const MOST_NAMED: usize = 20;

/// A client on its first message.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct New {
    pub set: String,
    /// As the door tells clients apart.
    pub client: String,
    /// Its address and User-Agent.
    pub who: String,
    /// The notice that names it is on its way.
    #[serde(skip)]
    is_being_told: bool,
    /// A notice that named it failed.
    #[serde(skip)]
    has_failed: bool,
}

impl New {
    pub fn of(set: &str, client: &str, who: &str) -> New {
        New {
            set: set.to_owned(),
            client: client.to_owned(),
            who: who.to_owned(),
            is_being_told: false,
            has_failed: false,
        }
    }
}

type Sent = Pin<Box<dyn Future<Output = std::io::Result<()>> + Send>>;

pub(super) struct NewClients {
    untold: PathBuf,
    /// The record of calls, which a notice names.
    calls: PathBuf,
    send: Box<dyn Fn(Value) -> Sent + Send + Sync>,
    waiting: Mutex<Waiting>,
}

#[derive(Default)]
struct Waiting {
    clients: Vec<New>,
    /// A client came less than [`TOGETHER`] ago, and what comes now is told
    /// with it or after it.
    is_open: bool,
    /// How many notices have failed since one last went.
    failures: u32,
    /// The next try of those that failed is set. There is never more than
    /// one, so a failing notifier is not asked ever more often.
    is_retry_set: bool,
}

impl NewClients {
    /// Tells through `send`, first of all those the node had not told when it
    /// last stopped. Called within the runtime.
    pub fn open(
        dir: &Path,
        calls: PathBuf,
        send: impl Fn(Value) -> Sent + Send + Sync + 'static,
    ) -> std::io::Result<Arc<NewClients>> {
        let untold = dir.join(UNTOLD);
        let clients: Vec<New> = match std::fs::read_to_string(&untold) {
            Ok(text) => (text.lines())
                .filter_map(|line| {
                    let read = serde_json::from_str(line);
                    if let Err(why) = &read {
                        eprintln!("ahjo: a line of {} does not read: {why}", untold.display());
                    }
                    read.ok()
                })
                .collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        let is_open = !clients.is_empty();
        let this = Arc::new(NewClients {
            untold,
            calls,
            send: Box::new(send),
            waiting: Mutex::new(Waiting {
                clients,
                is_open,
                ..Waiting::default()
            }),
        });
        if is_open {
            this.gather(Duration::ZERO);
        }
        Ok(this)
    }

    /// The clients that wait to be told.
    pub fn untold(&self) -> Vec<String> {
        let waiting = self.waiting();
        waiting.clients.iter().map(|c| c.client.clone()).collect()
    }

    /// `new` sent its first message.
    pub fn came(self: &Arc<Self>, new: New) {
        let mut waiting = self.waiting();
        let line = serde_json::to_string(&new).expect("a client is JSON");
        if let Err(why) = super::notice::append(&self.untold, &format!("{line}\n")) {
            eprintln!(
                "ahjo: keeping a client to tell in {} failed: {why}",
                self.untold.display()
            );
        }
        waiting.clients.push(new);
        if !std::mem::replace(&mut waiting.is_open, true) {
            self.gather(FIRST_WAITS);
        }
    }

    /// Tells those waiting after `wait`, and those that come after that when
    /// [`TOGETHER`] is over. It ends with the door.
    fn gather(self: &Arc<Self>, wait: Duration) {
        let began = Instant::now();
        let door = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep_until(began + wait).await;
            let Some(this) = door.upgrade() else { return };
            this.tell(&mut this.waiting());
            drop(this);
            tokio::time::sleep_until(began + TOGETHER).await;
            let Some(this) = door.upgrade() else { return };
            let mut waiting = this.waiting();
            waiting.is_open = false;
            this.tell(&mut waiting);
        });
    }

    /// Sends one notice of those waiting, beside everything else: a notifier
    /// that hangs holds up no later notice.
    fn tell(self: &Arc<Self>, waiting: &mut Waiting) {
        let mut told = Vec::new();
        for client in waiting.clients.iter_mut().filter(|c| !c.is_being_told) {
            client.is_being_told = true;
            told.push(client.clone());
        }
        if told.is_empty() {
            return;
        }
        let sent = (self.send)(notice(&told, &self.calls));
        let this = self.clone();
        tokio::spawn(async move {
            match sent.await {
                Ok(()) => this.forget(&told),
                Err(why) => this.failed(&told, &why),
            }
        });
    }

    /// The notice of `told` did not go: they are told with the next, which is
    /// tried after a wait that grows with each failure.
    fn failed(self: &Arc<Self>, told: &[New], why: &std::io::Error) {
        let told: HashSet<&str> = told.iter().map(|c| c.client.as_str()).collect();
        let mut waiting = self.waiting();
        for client in &mut waiting.clients {
            if told.contains(&*client.client) {
                client.is_being_told = false;
                client.has_failed = true;
            }
        }
        let doubled = 1 << waiting.failures.min(16);
        let wait = (FIRST_WAITS * doubled).min(LONGEST_WAIT);
        waiting.failures += 1;
        eprintln!("ahjo: the notice of a new connector client failed, to be tried again: {why}");
        if std::mem::replace(&mut waiting.is_retry_set, true) {
            return;
        }
        let door = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            let Some(this) = door.upgrade() else { return };
            let mut waiting = this.waiting();
            waiting.is_retry_set = false;
            // They may have gone meanwhile, with a notice of later ones.
            if (waiting.clients.iter()).any(|c| c.has_failed && !c.is_being_told) {
                this.tell(&mut waiting);
            }
        });
    }

    /// `told` need not be told again.
    fn forget(&self, told: &[New]) {
        let told: HashSet<&str> = told.iter().map(|c| c.client.as_str()).collect();
        let mut waiting = self.waiting();
        waiting.failures = 0;
        waiting.clients.retain(|c| !told.contains(&*c.client));
        let kept = if waiting.clients.is_empty() {
            std::fs::remove_file(&self.untold)
        } else {
            let lines: String = (waiting.clients.iter())
                .map(|c| serde_json::to_string(c).expect("a client is JSON") + "\n")
                .collect();
            write_private(&self.untold, &lines)
        };
        if let Err(why) = kept
            && why.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!(
                "ahjo: taking told clients out of {} failed: {why}",
                self.untold.display()
            );
        }
    }

    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn write_private(file: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    #[cfg(unix)]
    let private = Some(std::os::unix::fs::PermissionsExt::from_mode(0o600));
    #[cfg(not(unix))]
    let private = None;
    crate::whole_file::replace(file, private, |out| out.write_all(text.as_bytes()))
}

/// The notice that names `told`.
fn notice(told: &[New], calls: &Path) -> Value {
    let (subject, came) = match told {
        [
            New {
                set, client, who, ..
            },
        ] => (
            format!("Ahjo: a new client is using the {set} connector"),
            format!(
                "A client the node has not seen before sent its first message to the {set} \
                 connector: {client}, from {who}."
            ),
        ),
        _ => {
            let mut names: String = (told.iter().take(MOST_NAMED))
                .map(|New { client, who, .. }| format!("\n- {client}, from {who}"))
                .collect();
            if told.len() > MOST_NAMED {
                names += &format!("\n- and {} more", told.len() - MOST_NAMED);
            }
            (
                format!("Ahjo: {} new clients are using the connectors", told.len()),
                format!(
                    "{} clients the node has not seen before sent their first messages to the \
                     connectors:{names}",
                    told.len()
                ),
            )
        }
    };
    let body = format!(
        "{came}\n\n\
         If you just connected a chat app or it updated, this is it and nothing \
         needs doing. If not, someone may be using a stolen connector credential: \
         turn the connector off (Cloudflare Access or the tunnel) and look at {}.",
        calls.display()
    );
    json!({ "kind": "connector_write", "subject": subject, "body": body })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Each notice sent, with the seconds since the test began.
    type Told = Arc<Mutex<Vec<(u64, Value)>>>;

    fn door(dir: &Path, told: &Told) -> Arc<NewClients> {
        let (began, told) = (Instant::now(), told.clone());
        NewClients::open(dir, dir.join("calls"), move |notice| {
            let at = began.elapsed().as_secs();
            told.lock().unwrap().push((at, notice));
            Box::pin(async { Ok(()) })
        })
        .unwrap()
    }

    /// [`door`], but a notice fails while `is_down`.
    fn failing_door(dir: &Path, told: &Told, is_down: &Arc<AtomicBool>) -> Arc<NewClients> {
        let (began, told, is_down) = (Instant::now(), told.clone(), is_down.clone());
        NewClients::open(dir, dir.join("calls"), move |notice| {
            let at = began.elapsed().as_secs();
            told.lock().unwrap().push((at, notice));
            let is_down = is_down.load(Ordering::SeqCst);
            Box::pin(async move {
                match is_down {
                    true => Err(std::io::Error::other("no mail")),
                    false => Ok(()),
                }
            })
        })
        .unwrap()
    }

    /// Which of the clients `a` to `f` each notice named, and when.
    fn named(told: &Told) -> Vec<(u64, String)> {
        let told = told.lock().unwrap();
        let names = |notice: &Value| {
            let body = notice["body"].as_str().unwrap();
            ('a'..='f')
                .filter(|c| body.contains(&format!("agent={c} ")))
                .collect()
        };
        told.iter().map(|(at, n)| (*at, names(n))).collect()
    }

    fn come(door: &Arc<NewClients>, name: &str) {
        let client = format!("set=muse agent={name} user=-");
        door.came(New::of("muse", &client, "127.0.0.1:9"));
    }

    async fn seconds(n: u64) {
        tokio::time::sleep(Duration::from_secs(n)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn clients_that_come_together_are_told_together_and_the_first_within_a_minute() {
        let scratch = tempfile::tempdir().unwrap();
        let told = Told::default();
        let door = door(scratch.path(), &told);
        come(&door, "a");
        seconds(20).await;
        come(&door, "b");
        come(&door, "c");
        assert!(named(&told).is_empty());
        seconds(41).await;
        assert_eq!(named(&told), [(60, "abc".into())]);

        // Two more in the same ten minutes are one more notice.
        seconds(200).await;
        come(&door, "d");
        seconds(200).await;
        come(&door, "e");
        seconds(1_000).await;
        assert_eq!(named(&told)[1..], [(600, "de".into())]);

        // Later ones begin anew.
        come(&door, "f");
        seconds(61).await;
        assert_eq!(named(&told)[2..], [(1_521, "f".into())]);
        assert!(!scratch.path().join(UNTOLD).exists(), "all are told");
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_the_node_stopped_before_telling_is_told_when_it_starts() {
        let scratch = tempfile::tempdir().unwrap();
        let told = Told::default();
        let first = door(scratch.path(), &told);
        come(&first, "a");
        come(&first, "b");
        drop(first);
        seconds(700).await;
        assert!(named(&told).is_empty(), "the stopped node tells nothing");

        let again = door(scratch.path(), &told);
        assert_eq!(again.untold().len(), 2);
        seconds(1).await;
        assert_eq!(named(&told), [(0, "ab".into())]);
        drop(again);
        let _last = door(scratch.path(), &told);
        seconds(1).await;
        assert_eq!(named(&told).len(), 1, "once");
    }

    #[tokio::test(start_paused = true)]
    async fn a_notice_that_fails_is_tried_again_until_it_goes() {
        let scratch = tempfile::tempdir().unwrap();
        let (told, is_down) = (Told::default(), Arc::new(AtomicBool::new(true)));
        let door = failing_door(scratch.path(), &told, &is_down);
        come(&door, "a");
        seconds(90).await;
        assert_eq!(named(&told), [(60, "a".into())]);
        assert_eq!(door.untold().len(), 1);
        // One that comes meanwhile goes with it.
        come(&door, "b");
        is_down.store(false, Ordering::SeqCst);
        seconds(5_000).await;
        assert_eq!(named(&told)[1..], [(120, "ab".into())], "and once");
        assert!(!scratch.path().join(UNTOLD).exists());
    }

    #[tokio::test(start_paused = true)]
    async fn a_notifier_that_keeps_failing_is_asked_ever_less_but_never_given_up() {
        const DAY: u64 = 24 * 3600;
        let scratch = tempfile::tempdir().unwrap();
        let (told, is_down) = (Told::default(), Arc::new(AtomicBool::new(true)));
        let door = failing_door(scratch.path(), &told, &is_down);
        come(&door, "a");
        seconds(DAY).await;
        let tries = named(&told).len();
        assert!((24..=32).contains(&tries), "{tries} tries in a day");
        is_down.store(false, Ordering::SeqCst);
        seconds(3_601).await;
        assert_eq!(named(&told).len(), tries + 1);
        assert!(door.untold().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_whose_notice_failed_is_told_after_a_restart() {
        let scratch = tempfile::tempdir().unwrap();
        let (told, is_down) = (Told::default(), Arc::new(AtomicBool::new(true)));
        let first = failing_door(scratch.path(), &told, &is_down);
        come(&first, "a");
        seconds(61).await;
        assert_eq!(named(&told).len(), 1);
        drop(first);

        // It fails at the start too, and is tried again from there.
        let again = failing_door(scratch.path(), &told, &is_down);
        assert_eq!(again.untold().len(), 1);
        seconds(1).await;
        is_down.store(false, Ordering::SeqCst);
        seconds(5_000).await;
        assert_eq!(named(&told)[1..], [(0, "a".into()), (60, "a".into())]);
        assert!(again.untold().is_empty());
    }
}
