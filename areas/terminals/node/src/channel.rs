//! One client's terminals on the node's socket: the session list on connect
//! and whenever it changes, the launcher, and the panes it subscribes to: a
//! full screen first, then output as it happens. A subscription is a task
//! forwarding one pane's updates; dropping it costs the engine nothing. A
//! history of a pane the client watches goes out among those updates, at the
//! place it was read at, so the client can put it above its screen with no
//! line missing or twice. The overview is one more such task, sending every
//! session's first pane as text when it changed, at most twice a second. A
//! client resizes tmux only by claiming a session's sizing seat, and gives
//! every seat back when it goes. Launching and deleting sessions run in tasks
//! of their own and answer with a done frame. A client has at most one search
//! running; a new one, an empty one, or leaving stops it. Everything goes
//! through the [`Hub`], so a client sees every tmux server the node follows
//! as one.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ahjo_node_kit::{BoxFuture, Channel, Client};
use ahjo_term::control::PaneId;
use ahjo_term::engine::{PaneUpdate, Typed, Untaken};
use ahjo_term::search::Target;
use ahjo_terminals_contract::{self as contract, Up};
use tokio::sync::{Notify, broadcast, mpsc, watch};
use tokio::task::JoinHandle;

use crate::frames;
use crate::hub::{Hub, HubSent, Meets};
use crate::launch::Config;
use crate::launcher::Launcher;

/// Frames queued for one client before it counts as stuck.
const OUTBOX: usize = 1024;

/// How often the overview looks for changed panes.
const OVERVIEW_EVERY: Duration = Duration::from_millis(500);

/// The most thumbnails one look sends: 40 a second. Below that every changed
/// pane is sent each look; above it, those waiting longest go first.
const OVERVIEW_BATCH: usize = 20;

/// The pane that did not get what the client typed, and why.
type Unheard = (PaneId, Untaken);

pub(crate) struct Terminal {
    me: u64,
    hub: Arc<Hub>,
    /// The session list and the launcher as they were when the client came.
    /// They go before anything else: after a later list, the first would
    /// put back what that one had changed.
    first: VecDeque<Vec<u8>>,
    outbox: mpsc::Sender<Vec<u8>>,
    outgoing: mpsc::Receiver<Vec<u8>>,
    /// The panes that did not get what the client typed, and why.
    untaken: (
        mpsc::UnboundedSender<Unheard>,
        mpsc::UnboundedReceiver<Unheard>,
    ),
    changes: watch::Receiver<u64>,
    /// When the client connected: it is told only counts of a session's
    /// clients made since ([`frames::sessions`]).
    since: Instant,
    launcher_changes: watch::Receiver<Arc<Config>>,
    subscriptions: HashMap<PaneId, Subscription>,
    overview: Option<JoinHandle<()>>,
    searching: Option<JoinHandle<()>>,
    /// The client looks at the session list while it is connected.
    _looking: Vec<ahjo_term::engine::Looking>,
}

/// A pane the client watches: the task forwarding it, and the histories
/// asked for, which that task answers.
struct Subscription {
    task: JoinHandle<()>,
    asked: Arc<Asked>,
}

impl Subscription {
    fn start(
        hub: Arc<Hub>,
        pane: PaneId,
        outbox: mpsc::Sender<Vec<u8>>,
        asked: Vec<u32>,
    ) -> Subscription {
        let asked = Arc::new(Asked {
            ids: Mutex::new(Some(asked)),
            more: Notify::new(),
        });
        let task = tokio::spawn(forward(hub, pane, outbox, asked.clone()));
        Subscription { task, asked }
    }

    /// Stops the task and gives the histories it has not answered.
    async fn end(self) -> Vec<u32> {
        self.task.abort();
        let _ = self.task.await;
        self.asked.end()
    }
}

/// The histories a client asked for of a pane it watches, by their ids.
struct Asked {
    /// `None` once nothing is forwarded any more, so nothing answers.
    ids: Mutex<Option<Vec<u32>>>,
    more: Notify,
}

impl Asked {
    /// False if nothing answers any more.
    fn add(&self, id: u32) -> bool {
        let mut ids = self.ids.lock().unwrap();
        let Some(ids) = ids.as_mut() else {
            return false;
        };
        ids.push(id);
        self.more.notify_one();
        true
    }

    fn waiting(&self) -> Vec<u32> {
        self.ids.lock().unwrap().clone().unwrap_or_default()
    }

    fn answered(&self, id: u32) {
        if let Some(ids) = self.ids.lock().unwrap().as_mut() {
            ids.retain(|waiting| *waiting != id);
        }
    }

    fn end(&self) -> Vec<u32> {
        self.ids.lock().unwrap().take().unwrap_or_default()
    }
}

impl Terminal {
    /// A client's terminals, which send it the session list and the launcher
    /// first.
    pub(crate) fn new(client: Client, hub: Arc<Hub>, launcher: Arc<Launcher>) -> Terminal {
        let (outbox, outgoing) = mpsc::channel(OUTBOX);
        launcher.look();
        let mut launcher_changes = launcher.watch();
        let changes = hub.watch();
        let since = Instant::now();
        let looking = hub.look();
        hub.refresh_facts();
        let launcher_frame = frames::launcher(
            &launcher_changes.borrow_and_update(),
            &hub.users(),
            hub.notify_off(),
            hub.home(),
        );
        Terminal {
            me: client.id,
            first: VecDeque::from([sessions(&hub, client.id, since), launcher_frame]),
            hub,
            outbox,
            outgoing,
            untaken: mpsc::unbounded_channel(),
            changes,
            since,
            launcher_changes,
            subscriptions: HashMap::new(),
            overview: None,
            searching: None,
            _looking: looking,
        }
    }

    async fn handle(&mut self, up: Up) {
        let (hub, outbox, me) = (&self.hub, &self.outbox, self.me);
        match up {
            Up::Subscribe(pane) => {
                let asked = match self.subscriptions.remove(&pane) {
                    Some(old) => old.end().await,
                    None => Vec::new(),
                };
                let new = Subscription::start(hub.clone(), pane, outbox.clone(), asked);
                self.subscriptions.insert(pane, new);
            }
            Up::Unsubscribe(pane) => {
                if let Some(old) = self.subscriptions.remove(&pane) {
                    for id in old.end().await {
                        tokio::spawn(read_history(hub.clone(), pane, id, outbox.clone()));
                    }
                }
            }
            Up::Input(pane, data) => {
                if let Err(error) = hub
                    .type_input(pane, Typed::Keys(data), self.untaken.0.clone())
                    .await
                {
                    eprintln!("ahjo: input to %{pane}: {error:#}");
                }
            }
            Up::Paste(pane, text) => {
                if let Err(error) = hub
                    .type_input(pane, Typed::Paste(text), self.untaken.0.clone())
                    .await
                {
                    eprintln!("ahjo: paste to %{pane}: {error:#}");
                }
            }
            Up::Claim(pane, cols, rows) => {
                if let Err(error) = hub.claim(pane, me, cols, rows).await {
                    let refused = contract::claim_refused(pane, &format!("{error:#}"));
                    let _ = outbox.send(refused).await;
                }
            }
            Up::Release(pane) => {
                if let Err(error) = hub.release(pane, me).await {
                    eprintln!("ahjo: release for %{pane}: {error:#}");
                }
            }
            Up::Send {
                pane,
                id,
                enter,
                ready,
                above,
                text,
            } => {
                // Queued here, in order with input; tmux's answer is
                // awaited in a task so it holds up nothing else.
                let above = above.map(|bytes| bytes as usize);
                let meets = match ready {
                    true => Meets::Starting,
                    false => Meets::Open,
                };
                let queued = hub.deliver_as(pane, text, enter, meets, above).await;
                let outbox = outbox.clone();
                tokio::spawn(async move {
                    let delivered = match queued {
                        Ok(delivery) => delivery.await,
                        Err(error) => Err(error),
                    };
                    if let Err(error) = &delivered {
                        eprintln!("ahjo: send to %{pane}: {error:#}");
                    }
                    let outcome = frames::outcome(&delivered);
                    let _ = outbox.send(contract::delivered(pane, id, outcome)).await;
                });
            }
            Up::Overview(on) => {
                if let Some(old) = self.overview.take() {
                    old.abort();
                }
                if on {
                    self.overview = Some(tokio::spawn(thumbnails(hub.clone(), outbox.clone())));
                }
            }
            Up::Search { id, query } => {
                if let Some(old) = self.searching.take() {
                    old.abort();
                }
                if !query.is_empty() {
                    let task = search(hub.clone(), id, query, outbox.clone());
                    self.searching = Some(tokio::spawn(task));
                }
            }
            Up::History { pane, id } => {
                let watched = self.subscriptions.get(&pane);
                if !watched.is_some_and(|subscription| subscription.asked.add(id)) {
                    tokio::spawn(read_history(hub.clone(), pane, id, outbox.clone()));
                }
            }
        }
    }
}

impl Channel for Terminal {
    fn receive(&mut self, frame: Vec<u8>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            match contract::decode_up(&frame) {
                Ok(up) => self.handle(up).await,
                Err(error) => eprintln!("ahjo: bad frame: {error}"),
            }
        })
    }

    fn next(&mut self) -> BoxFuture<'_, Option<Vec<u8>>> {
        Box::pin(async move {
            if let Some(frame) = self.first.pop_front() {
                return Some(frame);
            }
            tokio::select! {
                frame = self.outgoing.recv() => frame,
                untaken = self.untaken.1.recv() => untaken.map(|(pane, why)| {
                    let why = match why {
                        Untaken::HarnessGone => contract::Untaken::AgentQuit,
                        Untaken::GivenUp => contract::Untaken::GivenUp,
                        Untaken::NoAnswer => contract::Untaken::NoAnswer,
                        Untaken::Refused => contract::Untaken::Refused,
                    };
                    contract::input_untaken(pane, why)
                }),
                changed = self.changes.changed() => {
                    changed.ok()?;
                    Some(sessions(&self.hub, self.me, self.since))
                }
                changed = self.launcher_changes.changed() => {
                    changed.ok()?;
                    let config = self.launcher_changes.borrow_and_update().clone();
                    Some(frames::launcher(
                        &config,
                        &self.hub.users(),
                        self.hub.notify_off(),
                        self.hub.home(),
                    ))
                }
            }
        })
    }
}

impl Drop for Terminal {
    /// The client went: its tasks stop and every seat it held goes back.
    fn drop(&mut self) {
        let tasks = std::mem::take(&mut self.subscriptions)
            .into_values()
            .map(|subscription| subscription.task)
            .chain(self.overview.take())
            .chain(self.searching.take());
        for task in tasks {
            task.abort();
        }
        let (hub, me) = (self.hub.clone(), self.me);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move { hub.release_all(me).await });
        }
    }
}

/// Runs one search over every pane, sending matches as they are found and
/// then how it ended.
async fn search(hub: Arc<Hub>, id: u32, query: String, outbox: mpsc::Sender<Vec<u8>>) {
    let panes = hub
        .sessions()
        .iter()
        .flat_map(|s| s.panes.iter().map(|pane| pane.id))
        .filter_map(|id| {
            let (server, pane) = hub.pane(id)?;
            Some(Target {
                backend: server.engine.backend().clone(),
                pane,
                id,
            })
        })
        .collect();
    let (found, mut matches) = mpsc::channel::<ahjo_term::search::Match>(64);
    let forward = {
        let outbox = outbox.clone();
        async move {
            while let Some(found) = matches.recv().await {
                if outbox
                    .send(ahjo_terminals_contract::found(
                        id,
                        found.pane,
                        found.line,
                        &found.context,
                    ))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }
    };
    let (summary, ()) = tokio::join!(ahjo_term::search::search(panes, &query, found), forward);
    let _ = outbox
        .send(ahjo_terminals_contract::searched(
            id,
            summary.matches,
            summary.panes,
            summary.truncated,
        ))
        .await;
}

/// Sends the history of a pane the client does not watch: with no screen to
/// be in step with, it is read on its own.
async fn read_history(hub: Arc<Hub>, pane: PaneId, id: u32, outbox: mpsc::Sender<Vec<u8>>) {
    let capture = match hub.pane(pane) {
        Some((server, own)) => ahjo_term::search::capture(server.backend(), own).await.ok(),
        None => None,
    };
    let frame = contract::history(id, pane, capture.as_deref());
    let _ = outbox.send(frame).await;
}

/// Forwards one pane until it goes or the client does, and then says of each
/// history still asked for that there is none.
async fn forward(hub: Arc<Hub>, pane: PaneId, outbox: mpsc::Sender<Vec<u8>>, asked: Arc<Asked>) {
    if forward_updates(&hub, pane, &outbox, &asked).await.is_ok() {
        let _ = outbox.send(contract::pane_gone(pane)).await;
    }
    for id in asked.end() {
        let _ = outbox.send(contract::history(id, pane, None)).await;
    }
}

/// Sends one pane's screen and then its updates, with each history asked for
/// where it comes among them. Ends once the pane goes, or with an error when
/// the client does.
async fn forward_updates(
    hub: &Hub,
    pane: PaneId,
    outbox: &mpsc::Sender<Vec<u8>>,
    asked: &Asked,
) -> Result<(), mpsc::error::SendError<Vec<u8>>> {
    // Again after falling behind: a fresh screen and what follows it replace
    // everything missed and what is still queued, which that screen holds.
    while let Some(mut stream) = hub.subscribe(pane) {
        if let Some(screen) = stream.screen.take() {
            outbox.send(frame(pane, &screen)).await?;
        }
        if !asked.waiting().is_empty() {
            asked.more.notify_one();
        }
        loop {
            let update = tokio::select! {
                update = stream.updates.recv() => update,
                () = asked.more.notified() => {
                    // Refused when the pane is gone, which the updates say
                    // too, or when its server does not answer.
                    if hub.history(pane).await.is_err() {
                        for id in asked.waiting() {
                            outbox.send(contract::history(id, pane, None)).await?;
                            asked.answered(id);
                        }
                    }
                    continue;
                }
            };
            match update {
                Ok(PaneUpdate::History(text)) => {
                    for id in asked.waiting() {
                        let history = contract::history(id, pane, text.as_deref());
                        outbox.send(history).await?;
                        asked.answered(id);
                    }
                }
                Ok(update) => outbox.send(frame(pane, &update)).await?,
                Err(broadcast::error::RecvError::Lagged(_)) => break,
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            }
        }
    }
    Ok(())
}

/// Sends the overview: every session's first pane as text, when it changed,
/// checked every [`OVERVIEW_EVERY`], at most [`OVERVIEW_BATCH`] at a time. Runs
/// until aborted or the client goes; a slow client delays the next check
/// rather than queueing more.
async fn thumbnails(hub: Arc<Hub>, outbox: mpsc::Sender<Vec<u8>>) {
    let mut seen = HubSent::default();
    let mut tick = tokio::time::interval(OVERVIEW_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        for thumb in hub.thumbnails(&mut seen, OVERVIEW_BATCH) {
            let frame = contract::thumbnail(thumb.pane, thumb.cols, thumb.rows, &thumb.text);
            if outbox.send(frame).await.is_err() {
                return;
            }
        }
    }
}

/// The sessions frame, with each session's last agent event.
fn sessions(hub: &Hub, me: u64, since: Instant) -> Vec<u8> {
    let list = hub.sessions();
    let events = hub.events(&list);
    frames::sessions(&list, &events, me, since, |session| hub.place(session))
}

/// The frame of an update that is not a history, which has an id of its own.
fn frame(pane: PaneId, update: &PaneUpdate) -> Vec<u8> {
    match update {
        PaneUpdate::History(_) => unreachable!("sent to those who asked"),
        PaneUpdate::Screen { cols, rows, bytes } => contract::screen(pane, *cols, *rows, bytes),
        PaneUpdate::Output(bytes) => contract::output(pane, bytes),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::Server;
    use ahjo_term::backend::tmux::Socket;
    use ahjo_term::engine::Engine;
    #[cfg(unix)]
    use ahjo_testkit::tmux::Server as Tmux;

    /// The app shows the last list it was sent, so a change that comes as
    /// the client does must not be followed by the list from before it.
    #[tokio::test]
    async fn what_was_so_when_a_client_came_is_sent_before_what_changed_since() {
        let dir = ahjo_testkit::fresh_dir("ahjo-channel-first");
        let engine = Arc::new(Engine::start(Socket::Path(dir.join("none"))));
        let hub = Arc::new(Hub::new(vec![Server { user: None, engine }]).unwrap());
        let launcher = Arc::new(Launcher::load(dir.join("launch.conf")).unwrap());
        // Which of two ready frames goes is chance, so one client may pass.
        for id in 0..50 {
            let mut terminal = Terminal::new(Client { id }, hub.clone(), launcher.clone());
            terminal.changes.mark_changed();
            terminal.launcher_changes.mark_changed();
            let first = [terminal.next().await, terminal.next().await];
            let kinds = first.map(|frame| frame.unwrap()[0]);
            assert_eq!(kinds, [contract::SESSIONS, contract::LAUNCHER]);
            assert!(terminal.first.is_empty() && terminal.outgoing.is_empty());
        }
        hub.stop().await;
    }

    /// A client of two servers, `other` with a session of two panes whose
    /// agent's last answer is kept, and a pane of each server.
    #[cfg(unix)]
    async fn client_of(own: &Tmux, other: &Tmux) -> (Terminal, String, [PaneId; 2]) {
        own.new_session("mine", 80, 24);
        other.new_session("theirs", 80, 24);
        other.run(&["split-window", "-t", "theirs"]);
        let server = |user: Option<&str>, tmux: &Tmux| Server {
            user: user.map(str::to_owned),
            engine: Arc::new(Engine::start_lazy(tmux.socket())),
        };
        let hub = Hub::new(vec![server(None, own), server(Some("guest"), other)]).unwrap();
        hub.ready().await.unwrap();
        let sessions = hub.sessions();
        let session = |name: &str| sessions.iter().find(|s| s.name == name).unwrap();
        let (mine, theirs) = (session("mine"), session("theirs"));
        let finished = crate::agent_events::Kind::Finished;
        let answer = crate::agent_events::Turn::Ended(Some("the old answer".to_owned()));
        hub.record_event(&theirs.id, finished, String::new(), answer)
            .unwrap();
        let launcher = Launcher::load(own.dir().join("launch.conf")).unwrap();
        let terminal = Terminal::new(Client { id: 1 }, Arc::new(hub), Arc::new(launcher));
        let panes = [mine.panes[0].id, theirs.panes[0].id];
        (terminal, theirs.id.clone(), panes)
    }

    /// Types `keys` in turn as the client does; each waits for those before.
    #[cfg(unix)]
    async fn type_all(terminal: &mut Terminal, pane: PaneId, keys: &[&[u8]]) {
        let typed = async {
            for keys in keys {
                let frame = contract::encode_up(&Up::Input(pane, keys.to_vec()));
                terminal.receive(frame).await;
            }
        };
        (tokio::time::timeout(std::time::Duration::from_secs(20), typed).await)
            .expect("the typing goes on");
    }

    #[cfg(unix)]
    async fn is_typed(tmux: &Tmux, text: &str) {
        ahjo_testkit::tmux::eventually("the text typed", || {
            let screen = tmux.run(&["capture-pane", "-p", "-t", "mine"]);
            screen.contains(text).then_some(())
        })
        .await;
    }

    /// Which pane of a session is the agent's only its server says. One that
    /// does not holds up no typing elsewhere, and the kept answer is over.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn enter_on_a_server_that_does_not_answer_holds_up_no_other_terminal() {
        let (Some(own), Some(other)) = (Tmux::start(), Tmux::start()) else {
            return;
        };
        let (mut terminal, session, [mine, theirs]) = client_of(&own, &other).await;
        assert!(terminal.hub.answer(&session).is_some());
        let hangs = other.hang();
        type_all(&mut terminal, theirs, &[b"\r"]).await;
        assert!(terminal.hub.answer(&session).is_none(), "it may be old");
        type_all(&mut terminal, mine, &[b"echo it-goes-on\r"]).await;
        is_typed(&own, "it-goes-on").await;
        drop(hangs);
        terminal.hub.stop().await;
    }

    /// Its session takes a few keys, and then none until it answers.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn much_typed_on_a_server_that_does_not_answer_holds_up_no_other_terminal() {
        let (Some(own), Some(other)) = (Tmux::start(), Tmux::start()) else {
            return;
        };
        let (mut terminal, _, [mine, theirs]) = client_of(&own, &other).await;
        let hangs = other.hang();
        type_all(&mut terminal, theirs, &[b"x".as_slice(); 200]).await;
        type_all(&mut terminal, mine, &[b"echo it-goes-on\r"]).await;
        is_typed(&own, "it-goes-on").await;
        drop(hangs);
        terminal.hub.stop().await;
    }

    /// Taking a terminal's size, as opening it or a resize of the app does,
    /// and a text for its agent, each ask its server something first.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_claim_or_a_send_on_a_server_that_does_not_answer_holds_up_no_other_terminal() {
        for is_claim in [true, false] {
            let (Some(own), Some(other)) = (Tmux::start(), Tmux::start()) else {
                return;
            };
            let (mut terminal, _, [mine, theirs]) = client_of(&own, &other).await;
            let (server, _) = terminal.hub.pane(theirs).unwrap();
            server.engine.runs_harness("$0");
            let asks = match is_claim {
                true => Up::Claim(theirs, 100, 30),
                false => Up::Send {
                    pane: theirs,
                    id: 1,
                    enter: true,
                    ready: true,
                    above: None,
                    text: "a brief".to_owned(),
                },
            };
            let hangs = other.hang();
            let frame = contract::encode_up(&asks);
            // Before the server is known to be silent, and after.
            for _ in 0..2 {
                let received = terminal.receive(frame.clone());
                (tokio::time::timeout(std::time::Duration::from_secs(20), received).await)
                    .expect("the loop goes on");
            }
            type_all(&mut terminal, mine, &[b"echo it-goes-on\r"]).await;
            is_typed(&own, "it-goes-on").await;
            drop(hangs);
            terminal.hub.stop().await;
        }
    }
}
