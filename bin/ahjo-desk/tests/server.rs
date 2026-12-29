//! The Desk on Ahjo Desk's own server: the desks of a home found from its
//! address, an answer with a file and marks, and a home that is away.

#[path = "support/home.rs"]
mod home;
mod support;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ahjo_app_desk::answer::Verdict;
use ahjo_app_desk::app::{DeskApp, Pic, Reach};
use ahjo_app_desk::desk::{self, Place, Unread};
use ahjo_app_desk::marks::Tool;
use ahjo_app_desk::model::{Compare, Mark, Stamp};
use ahjo_app_kit::frame::Status as Said;
use ahjo_desk_contract::{
    self as wire, AskAnswer, DeskWait, Draft, DraftChoice, DraftDoc, DraftQuestion, Status, Tmux,
    UntoldList,
};
use gpui::{Entity, VisualTestContext};
use home::{Server, open, show, titled};
use serde_json::json;
use support::*;

const DESKS: &str = "[desk]\nuser = \"Robin\"\n\
    [desk.desks.lamps]\nname = \"Lamps\"\nprefix = \"L\"\n\
    [desk.desks.boats]\nname = \"Boats\"\nprefix = \"B\"\n\
    [desk.desks.boats.world]\nground = \"#0e1712\"\nraised = \"#15211a\"\n\
    line = \"#25362a\"\nink = \"#ede6d4\"\ndim = \"#9eaa92\"\n";

fn after_undo(cx: &mut VisualTestContext) {
    let undo = Duration::from_millis(ahjo_app_desk::tokens::UNDO_MS);
    cx.executor().advance_clock(undo);
    cx.run_until_parked();
}

#[gpui::test]
fn a_homes_desks_are_found_and_answered_from_its_address(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server");
    let server = Server::start(&dir, DESKS);
    let shown = Draft {
        media: vec![server.picture("oak.png")],
        options: (["Oak", "Ash"].into_iter())
            .map(|name| DraftChoice {
                name: Some(name.into()),
                ..Default::default()
            })
            .collect(),
        session: Some("lamp-maker".into()),
        // Renamed since it asked.
        tmux: Some(Tmux {
            socket: "/tmp/tmux".into(),
            id: "$0".into(),
            created: 7,
            pane: "%1".into(),
        }),
        ..titled("Which wood?")
    };
    assert_eq!(server.post("lamps", None, shown), "L1");
    let grill = Draft {
        questions: vec![DraftQuestion {
            title: Some("How many?".into()),
            ..Default::default()
        }],
        ..titled("Three lamps")
    };
    server.post("lamps", None, grill);
    let doc = Draft {
        doc: Some(DraftDoc {
            name: Some("keel.md".into()),
            text: Some("The keel is oak.".into()),
            ..Default::default()
        }),
        ..titled("The keel")
    };
    server.post("boats", None, doc);

    let node = FakeNode::start(&["lamp-lead"], &[]);
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    until(cx, "both desks", |cx| {
        app.read_with(cx, |a, _| {
            let names: Vec<String> = a.on().map(|(_, d)| d.name()).collect();
            a.queue().len() == 3 && names.len() == 2
        })
    });
    // The address itself is no desk, on or off.
    app.read_with(cx, |a, _| {
        let urls: Vec<&str> = a.desks.iter().map(|d| &*d.place.url).collect();
        assert_eq!(urls.len(), 2, "{urls:?}");
    });
    let boats = app.read_with(cx, |a, _| {
        a.desks.iter().position(|d| d.name() == "Boats").unwrap()
    });
    until(cx, "the boats' world", |cx| {
        app.read_with(cx, |a, _| a.desks[boats].world.is_some())
    });

    // Marked, with a file, and answered by a pick.
    show(&app, cx, "L1");
    let file = dir.join("grain & knots.txt");
    std::fs::write(&file, b"close grain").unwrap();
    let stage = centre(cx, "stage");
    let paths = gpui::ExternalPaths(std::iter::once(file).collect());
    cx.simulate_event(gpui::FileDropEvent::Entered {
        position: stage,
        paths,
    });
    cx.simulate_event(gpui::FileDropEvent::Submit { position: stage });
    until(cx, "the file", |cx| {
        app.read_with(cx, |a, _| !a.draft().attachments.is_empty())
    });
    let url = app.read_with(cx, |a, _| {
        let (draft, at) = (a.draft(), a.current.clone().unwrap());
        desk::attachment_url(&a.desks[at.0].place.url, &draft.attachments[0])
    });
    let sent = desk::runtime().block_on(desk::media(url)).unwrap();
    assert_eq!(sent, b"close grain");
    app.update(cx, |a, cx| {
        let draft = a.draft_mut().unwrap();
        draft.pick = Some(1);
        draft.words = "As pale as it comes".into();
        draft.marks = Some(vec![Mark {
            id: "k1".into(),
            kind: "stamp".into(),
            media: Some("m1".into()),
            points: vec![[0.5, 0.25]],
            stamp: Some(Stamp::Keep),
            ..Default::default()
        }]);
        a.send(Verdict::Send, cx);
    });
    after_undo(cx);
    until(cx, "the session told", |_| !node.sent().is_empty());
    let told = node.sent();
    assert_eq!(told[0].0, "lamp-lead", "by the name it has now");
    let ask = server.ask("lamps", "L1");
    let said = ask.now.answer.as_ref().unwrap();
    assert_eq!(
        (&*said.options, &*said.comment),
        (&["Ash".to_owned()][..], "As pale as it comes")
    );
    assert_eq!(said.attachments[0].name, "grain & knots.txt");
    assert_eq!(ask.now.marks[0].id, "k1");

    // A new round shows on its own, its earlier round beside it.
    server.post("lamps", Some("L1"), titled("Ash, then?"));
    until(cx, "the new round", |cx| {
        app.read_with(cx, |a, _| {
            let ask = a.desks.iter().flat_map(|d| &d.asks).find(|a| a.id == "L1");
            ask.is_some_and(|a| a.round() == 2 && a.history.len() == 1 && a.is_open())
        })
    });

    // Dropped as a third round is posted: that one was never seen, and stays.
    show(&app, cx, "L1");
    app.update(cx, |a, cx| a.drop_ask(cx));
    server.post("lamps", Some("L1"), titled("Or elm?"));
    after_undo(cx);
    until(cx, "the drop refused", |cx| {
        app.read_with(cx, |a, _| !a.outgoing.is_busy())
    });
    let ask = server.ask("lamps", "L1");
    assert_eq!((ask.now.round, ask.now.status), (3, Status::Open));
    let _ = std::fs::remove_dir_all(dir);
}

/// A desk with a repository shows once the node has said how its project
/// stands. Until then it is no news that there are none.
#[gpui::test]
fn desks_whose_projects_are_not_known_yet_are_said_to_be_read(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-reading");
    let desks = "[desk]\nuser = \"Robin\"\n[desk.desks.lamps]\nname = \"Lamps\"\n\
        prefix = \"L\"\nrepo = \"/p/lamps\"\n";
    let server = Server::start(&dir, desks);
    // A node that takes the question and never answers.
    let node = TcpListener::bind("127.0.0.1:0").unwrap();
    let config = json!({"node": format!("http://{}", node.local_addr().unwrap())});
    std::fs::write(dir.join("desk.json"), config.to_string()).unwrap();
    let (app, cx) = open_at(vec![Place::parse(&server.url)], None, &dir, false, cx);
    until(cx, "the desk listed", |cx| {
        app.read_with(cx, |a, _| a.desks[0].place.repo == "/p/lamps")
    });
    assert!(!app.read_with(cx, |a, _| a.statuses_known()));
    assert!(cx.debug_bounds("empty-Reaching the desks…").is_some());
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn a_home_that_is_away_shows_what_was_last_read_and_keeps_the_answer(
    cx: &mut gpui::TestAppContext,
) {
    let dir = scratch("server-away");
    let server = Server::start(&dir, DESKS);
    let shown = Draft {
        media: vec![server.picture("oak.png")],
        ..titled("Which wood?")
    };
    server.post("lamps", None, shown);
    server.post("boats", None, titled("Which keel?"));
    let kept = dir.join("desk-read");
    {
        let (_app, cx) = open(&server, None, &dir, cx);
        until(cx, "both desks kept", |cx| {
            cx.executor().advance_clock(Duration::from_secs(5));
            let files = std::fs::read_dir(&kept).into_iter().flatten().flatten();
            let is_whole = |path: &Path| path.extension().is_some_and(|end| end == "json");
            files.filter(|file| is_whole(&file.path())).count() == 2
        });
    }
    drop(server);

    let url = std::fs::read_to_string(dir.join("at")).unwrap();
    let places = vec![Place::parse(&format!("http://{url}"))];
    let (app, cx) = open_at(places, None, &dir, true, cx);
    until(cx, "that it is away", |cx| {
        app.read_with(cx, |a, _| {
            (a.on()).all(|(_, d)| matches!(&d.reach, Reach::Away(e) if e.code == "no_answer"))
        })
    });
    app.read_with(cx, |a, _| {
        assert_eq!(a.queue().len(), 2, "as last read");
        assert!(a.desks.iter().all(|d| d.state() == "cannot be reached"));
    });
    show(&app, cx, "L1");
    let picture = |cx: &mut VisualTestContext, is: fn(&Pic) -> bool| {
        app.read_with(cx, |a, _| a.pictures.values().any(is))
    };
    until(cx, "that the picture did not come", |cx| {
        picture(cx, |pic| matches!(pic, Pic::Failed(_)))
    });
    let send = |cx: &mut VisualTestContext| {
        app.update(cx, |a, cx| a.send(Verdict::Send, cx));
        after_undo(cx);
        until(cx, "it went or not", |cx| {
            app.read_with(cx, |a, _| !a.outgoing.is_busy())
        });
    };
    app.update(cx, |a, _| a.draft_mut().unwrap().words = "Ash".into());
    send(cx);
    let words = |cx: &mut VisualTestContext| {
        app.read_with(cx, |a, _| -> BTreeMap<String, String> {
            let of =
                |((_, id, _), draft): (&(String, String, u32), &ahjo_app_desk::answer::Draft)| {
                    (id.clone(), draft.words.clone())
                };
            a.drafts.iter().map(of).collect()
        })
    };
    assert_eq!(words(cx)["L1"], "Ash");

    // Home again: nothing goes by itself, and all of it when he sends.
    let server = Server::start(&dir, DESKS);
    app.update(cx, |a, cx| a.refresh_all(cx));
    until(cx, "its desks", |cx| {
        app.read_with(cx, |a, _| a.on().all(|(_, d)| matches!(d.reach, Reach::Ok)))
    });
    assert!(server.ask("lamps", "L1").now.answer.is_none());
    show(&app, cx, "L1");
    until(cx, "the picture", |cx| {
        picture(cx, |pic| matches!(pic, Pic::Ready { full: true, .. }))
    });
    send(cx);
    let ask = server.ask("lamps", "L1");
    assert_eq!(ask.now.answer.unwrap().comment, "Ash");
    assert!(words(cx).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_server_too_far_apart_is_refused_with_what_to_upgrade() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/lamps", listener.local_addr().unwrap());
    let greets =
        json!({"product": "desk", "instance": "main", "version": "9.2.0", "serves": "9.1.0"});
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let body = greets.to_string();
            let length = body.len();
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-length: {length}\r\n\r\n{body}"
            );
        }
    });
    let read = desk::runtime().block_on(desk::asks(url));
    let Err(Unread::Wrong(error)) = read else {
        panic!("{read:?}");
    };
    assert_eq!(error.code, "too_far_apart");
    assert!(
        error.message.ends_with("run ahjo upgrade on this machine"),
        "{error}"
    );
}

/// `server` from an address of its own, connected to a brain that is there:
/// all but its connections is what it answers itself.
struct Connected {
    url: String,
    on: Arc<AtomicBool>,
}

impl Connected {
    fn start(server: &Server) -> Connected {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (on, behind) = (Arc::new(AtomicBool::new(true)), server.url.clone());
        let switch = on.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (switch, behind) = (switch.clone(), behind.clone());
                std::thread::spawn(move || answer(stream.unwrap(), &switch, &behind));
            }
        });
        Connected { url, on }
    }
}

/// A request's head and body; none when nobody asked.
fn request(stream: &TcpStream) -> Option<(String, Vec<u8>)> {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let (mut head, mut length) = (String::new(), 0);
    while !head.ends_with("\r\n\r\n") {
        let start = head.len();
        if reader.read_line(&mut head).unwrap_or(0) == 0 {
            return None;
        }
        let line = head[start..].to_ascii_lowercase();
        if let Some(said) = line.strip_prefix("content-length:") {
            length = said.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    Some((head, body))
}

/// What the server `behind` answers.
fn passed_on(behind: &str, head: &str, body: &[u8]) -> Vec<u8> {
    let mut server = TcpStream::connect(behind.trim_start_matches("http://")).unwrap();
    server.write_all(head.as_bytes()).unwrap();
    server.write_all(body).unwrap();
    let mut said = vec![];
    let _ = server.read_to_end(&mut said);
    said
}

fn answer(mut stream: TcpStream, on: &AtomicBool, behind: &str) {
    let Some((head, body)) = request(&stream) else {
        return;
    };
    let asked = |name: &str| head.starts_with(&format!("POST /api/call/{name} "));
    let said = if asked("connection_edit") {
        let change: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            (&change["product"], &change["instance"]),
            (&json!("brain"), &json!("main"))
        );
        on.store(change["on"].as_bool().unwrap(), Ordering::SeqCst);
        json!({"changed": true, "connection": change})
    } else if asked("connection_list") {
        let is_on = on.load(Ordering::SeqCst);
        let brain = json!({"product": "brain", "instance": "main", "on": is_on,
                           "working": is_on, "why": null});
        json!({"connections": [brain]})
    } else {
        let _ = stream.write_all(&passed_on(behind, &head, &body));
        return;
    };
    let said = said.to_string();
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{said}",
        said.len()
    );
}

fn status(app: &Entity<DeskApp>, cx: &mut VisualTestContext) -> Option<String> {
    app.read_with(cx, |a, cx| {
        let frame = a.frame.read(cx);
        frame.status_shown().map(|said| said.text.clone())
    })
}

/// `server` from an address of its own, which answers one command as the test
/// has it.
struct Relay {
    url: String,
    plan: Arc<Mutex<Plan>>,
}

#[derive(Default)]
struct Plan {
    /// The command that fails.
    fails: &'static str,
    /// Those before the one that brings an answer do not, and that one is
    /// slow: it comes only after another has failed.
    is_first_slow: bool,
    failed: usize,
    /// The change that the last wait for one had seen.
    waits_after: Option<i64>,
}

impl Relay {
    fn start(server: &Server) -> Relay {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (plan, behind) = (Arc::new(Mutex::new(Plan::default())), server.url.clone());
        let its = plan.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (plan, behind) = (its.clone(), behind.clone());
                std::thread::spawn(move || relayed(stream.unwrap(), &plan, &behind));
            }
        });
        Relay { url, plan }
    }

    fn fails(&self, command: &'static str, is_first_slow: bool) {
        let mut plan = self.plan.lock().unwrap();
        (plan.fails, plan.is_first_slow, plan.failed) = (command, is_first_slow, 0);
    }

    fn failed(&self) -> usize {
        self.plan.lock().unwrap().failed
    }
}

fn relayed(mut stream: TcpStream, plan: &Mutex<Plan>, behind: &str) {
    let Some((head, body)) = request(&stream) else {
        return;
    };
    let asked = |name: &str| head.starts_with(&format!("POST /api/call/{name} "));
    let is_it = {
        let mut plan = plan.lock().unwrap();
        if asked("desk_wait") {
            let wait: serde_json::Value = serde_json::from_slice(&body).unwrap();
            plan.waits_after = wait["after"].as_i64();
        }
        !plan.fails.is_empty() && asked(plan.fails)
    };
    let said = passed_on(behind, &head, &body);
    if is_it {
        let brings_it = String::from_utf8_lossy(&said).contains("ChatGPT");
        let mut its = plan.lock().unwrap();
        if !its.is_first_slow {
            its.failed += 1;
            let why = json!({"code": "failed", "message": "not now"}).to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 500 Failed\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{why}",
                why.len()
            );
            return;
        }
        its.is_first_slow = !brings_it;
        drop(its);
        while brings_it && plan.lock().unwrap().failed == 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let _ = stream.write_all(&said);
}

/// The desk fails once to say whose session is to be told: it is asked again,
/// though nothing changes there any more (ahjo-fgsu).
#[gpui::test]
fn a_desk_that_fails_to_say_what_is_untold_is_asked_again(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-untold-fails");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", None));
    let (relay, node) = (Relay::start(&server), FakeNode::start(&["lamp-maker"], &[]));
    let (app, cx) = open_relayed(&relay, &node, &dir, cx);
    settled(&app, cx, 0);
    relay.fails("untold_list", false);
    answer_in(&server, "L1", "ChatGPT");
    until(cx, "the failure", |_| relay.failed() > 0);
    has_read_all(&relay, &server, cx);
    relay.fails("", false);
    told(&node, cx, 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// The read that brings an answer is slow, and dropped for a later one that
/// fails: its session is told all the same (ahjo-fgsu).
#[gpui::test]
fn an_answer_whose_read_was_overtaken_is_told(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-overtaken");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", None));
    let (relay, node) = (Relay::start(&server), FakeNode::start(&["lamp-maker"], &[]));
    let (app, cx) = open_relayed(&relay, &node, &dir, cx);
    settled(&app, cx, 0);
    relay.fails("ask_sync", true);
    answer_in(&server, "L1", "ChatGPT");
    has_read_all(&relay, &server, cx);
    assert!(relay.failed() > 0);
    relay.fails("", false);
    told(&node, cx, 1);
    let _ = std::fs::remove_dir_all(dir);
}

fn open_relayed<'a>(
    relay: &Relay,
    node: &FakeNode,
    dir: &Path,
    cx: &'a mut gpui::TestAppContext,
) -> (Entity<DeskApp>, &'a mut VisualTestContext) {
    let desk = Place::parse(&format!("Lamps={}/lamps", relay.url));
    open_at(vec![desk], Some(node), dir, true, cx)
}

/// Until the app only waits for what comes after the desk's last change.
fn has_read_all(relay: &Relay, server: &Server, cx: &mut VisualTestContext) {
    let last = server.call(&DeskWait {
        desk: Some("lamps".into()),
        ..Default::default()
    });
    until(cx, "that it waits for the next change", |_| {
        relay.plan.lock().unwrap().waits_after == Some(last.change)
    });
}

#[gpui::test]
fn a_connection_is_said_once_with_an_undo_and_switched_in_settings(cx: &mut gpui::TestAppContext) {
    const SAID: &str = "Ahjo Brain found and connected. You can turn it off in Settings.";
    let dir = scratch("server-connections");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, titled("Which wood?"));
    let brain = Connected::start(&server);
    let is_on = || brain.on.load(Ordering::SeqCst);
    let places = || vec![Place::parse(&brain.url)];
    {
        let (app, cx) = open_at(places(), None, &dir, true, cx);
        until(cx, "the notice", |cx| status(&app, cx).is_some());
        assert_eq!(status(&app, cx).unwrap(), SAID);
        // Other words cover it: it is said again once they are gone.
        app.update(cx, |a, cx| a.fail("Not sent", cx));
        cx.run_until_parked();
        assert_eq!(status(&app, cx).unwrap(), "Not sent");
        app.update(cx, |a, cx| {
            let at = a.frame.read(cx).status_shown().unwrap().at;
            a.frame.update(cx, |f, cx| f.withdraw(at, cx));
        });
        cx.run_until_parked();
        assert_eq!(status(&app, cx).unwrap(), SAID);
        let undo = app.read_with(cx, |a, cx| {
            let said = a.frame.read(cx).status_shown().unwrap().clone();
            said.action.unwrap()
        });
        assert_eq!(undo.0, "Undo");
        cx.update(|window, cx| (undo.1)(window, cx));
        until(cx, "it off", |_| !is_on());
        assert_eq!(status(&app, cx), None);

        // In Settings it is off, and is turned on again.
        cx.update(|window, cx| app.update(cx, |a, cx| a.toggle_settings(window, cx)));
        cx.run_until_parked();
        for _ in 0..3 {
            click(cx, "connection-0-0");
        }
        until(cx, "it on", |_| is_on());
        until(cx, "it said to work", |cx| {
            app.read_with(cx, |a, _| {
                let (_, listed) = a.connections.iter().next().unwrap();
                listed.unwrap().as_ref().unwrap()[0].working
            })
        });
        assert_eq!(status(&app, cx), None, "no news to who turned it on");
        // Its settings are written a moment after they change.
        cx.executor().advance_clock(Duration::from_secs(5));
        until(cx, "it kept", |_| {
            std::fs::read_to_string(dir.join("desk.json")).is_ok_and(|kept| kept.contains("told"))
        });
    }
    let (app, cx) = open_at(places(), None, &dir, true, cx);
    until(cx, "its connections", |cx| {
        app.read_with(cx, |a, _| {
            a.connections.iter().any(|(_, listed)| listed.is_some())
        })
    });
    assert_eq!(status(&app, cx), None, "said once");
    let _ = std::fs::remove_dir_all(dir);
}

/// He answers `id` in `via`, not in a Desk app.
fn answer_in(server: &Server, id: &str, via: &str) {
    server.call(&answered(id, via));
}

fn answered(id: &str, via: &str) -> AskAnswer {
    AskAnswer {
        desk: Some("lamps".into()),
        id: id.into(),
        round: 1,
        stored: 0,
        revision: None,
        verdict: wire::Verdict::Marks,
        options: vec![],
        comment: "Oak".into(),
        answers: BTreeMap::new(),
        attachments: vec![],
        marks: None,
        via: Some(via.into()),
        to_tell: false,
    }
}

/// Whether the Desk has asked the desk for every telling there is, and is
/// done with them.
fn settled(app: &Entity<DeskApp>, cx: &mut VisualTestContext, answered: usize) {
    until(cx, "the answers read and told", |cx| {
        later(cx);
        app.read_with(cx, |a, _| {
            let asks = a.desks.iter().flat_map(|d| &d.asks);
            asks.filter(|ask| ask.answer.is_some()).count() == answered
                && !a.tells()
                && !a.outgoing.is_busy()
        })
    });
}

/// Has each of two Desks read its asks. What was last read of a desk is kept
/// once for a process, and a Desk is one: here, where two share it, the read of
/// one can keep the change from the other.
fn each_reads(apps: [&Entity<DeskApp>; 2], cx: &mut VisualTestContext) {
    for app in apps {
        app.update(cx, |a, cx| a.refresh_all(cx));
    }
}

/// The session that asked is told of an answer he gave on the browser page
/// or in a chat, once, whichever of two open Desks does it and however often
/// they start; and as before of one he sends from the Desk (ahjo-gno1).
#[gpui::test]
fn a_session_is_told_once_of_an_answer_given_elsewhere(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-elsewhere");
    let other = scratch("server-elsewhere-2");
    let server = Server::start(&dir, DESKS);
    for title in ["Page", "Chat", "Here", "Closed app", "Waits"] {
        let ask = Draft {
            session: Some("lamp-maker".into()),
            ..titled(title)
        };
        server.post("lamps", None, ask);
    }
    // Another session, which asked nothing. The node fails now and then.
    let node = FakeNode::start(&["lamp-maker", "bystander"], &[]);
    node.state.lock().unwrap().fails_lists = 1;
    {
        let (one, cx) = open(&server, Some(&node), &dir, cx);
        let (two, cx) = open(&server, Some(&node), &other, cx);
        for app in [&one, &two] {
            until(cx, "the asks", |cx| {
                app.read_with(cx, |a, _| a.queue().len() == 5)
            });
        }
        answer_in(&server, "L1", "the browser page");
        told(&node, cx, 1);
        answer_in(&server, "L2", "ChatGPT");
        told(&node, cx, 2);
        show(&one, cx, "L3");
        one.update(cx, |a, cx| {
            a.draft_mut().unwrap().words = "Ash".into();
            a.send(Verdict::Send, cx);
        });
        told(&node, cx, 3);
        each_reads([&one, &two], cx);
        settled(&one, cx, 3);
        settled(&two, cx, 3);
        for app in [one, two] {
            // As when it is closed: it tells nobody any more.
            app.update(cx, |a, _| a.config.tell_session = false);
        }
    }
    // Answered while no Desk is open.
    answer_in(&server, "L4", "ChatGPT");
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    told(&node, cx, 4);
    settled(&app, cx, 4);
    let sent = node.sent();
    let told: Vec<(&str, bool)> = [
        "L1 on the browser page (",
        "L2 on ChatGPT (",
        "L3 (",
        "L4 on ChatGPT (",
    ]
    .into_iter()
    .map(|words| {
        (
            words,
            sent.iter().filter(|(_, text)| text.contains(words)).count() == 1,
        )
    })
    .collect();
    assert!(
        sent.len() == 4 && told.iter().all(|(_, once)| *once),
        "{told:?} {sent:?}"
    );
    assert!(sent.iter().all(|(to, _)| to == "lamp-maker"), "{sent:?}");
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(other);
}

/// While the node is away nothing is taken, so that nothing is lost: it is
/// told once the node answers.
#[gpui::test]
fn an_answer_given_elsewhere_waits_for_the_node(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-node-away");
    let server = Server::start(&dir, DESKS);
    let ask = Draft {
        session: Some("lamp-maker".into()),
        ..titled("Which wood?")
    };
    server.post("lamps", None, ask);
    let node = FakeNode::start(&["lamp-maker"], &[]);
    let away = FakeNode {
        url: "http://127.0.0.1:1".into(),
        state: node.state.clone(),
    };
    let (app, cx) = open(&server, Some(&away), &dir, cx);
    answer_in(&server, "L1", "ChatGPT");
    until(cx, "that the node is away", |cx| {
        app.read_with(cx, |a, _| a.tells())
    });
    assert_eq!(untold(&server), ["L1"]);
    app.update(cx, |a, _| a.config.node = node.url.clone());
    until(cx, "it told", |cx| {
        let again = Duration::from_millis(ahjo_app_desk::tokens::TELL_AGAIN_MS);
        cx.executor().advance_clock(again);
        node.sent().len() == 1
    });
    all_told(&server, cx);
    let _ = std::fs::remove_dir_all(dir);
}

/// Until the desk has heard that all is told.
fn all_told(server: &Server, cx: &mut VisualTestContext) {
    until(cx, "nothing left to tell", |_| untold(server).is_empty());
}

/// What the desk knows of the first telling it keeps.
fn telling(server: &Server) -> Option<wire::Telling> {
    first_untold(server).map(|it| it.telling)
}

fn first_untold(server: &Server) -> Option<wire::Untold> {
    let listed = server.call(&UntoldList {
        desk: Some("lamps".into()),
    });
    listed.asks.into_iter().next()
}

/// The lamps' asks whose sessions are still to be told.
fn untold(server: &Server) -> Vec<String> {
    let listed = server.call(&UntoldList {
        desk: Some("lamps".into()),
    });
    listed.asks.into_iter().map(|ask| ask.id).collect()
}

/// An ask of the session named `lamp-maker`, which the tmux session `id` was.
fn from_the_maker(title: &str, id: Option<&str>) -> Draft {
    Draft {
        session: Some("lamp-maker".into()),
        tmux: id.map(|id| Tmux {
            socket: "/tmp/tmux".into(),
            id: id.into(),
            created: 7,
            pane: "%1".into(),
        }),
        ..titled(title)
    }
}

/// The failure's words, once it offers where an answer can go instead.
fn offered(app: &Entity<DeskApp>, cx: &mut VisualTestContext) -> String {
    let mut words = String::new();
    until(cx, "the offer", |cx| {
        let said = app.read_with(cx, |a, cx| a.frame.read(cx).status_shown().cloned());
        let said = said.filter(|said| said.action.is_some());
        words = said.map(|said| said.text).unwrap_or_default();
        !words.is_empty()
    });
    words
}

/// Answered in the browser, which is then the window in front: its session is
/// told all the same, and the Desk behind reads no asks for it (ahjo-gno1).
#[gpui::test]
fn a_session_is_told_while_the_desk_is_behind_another_window(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-behind");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", None));
    let node = FakeNode::start(&["lamp-maker"], &[]);
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    settled(&app, cx, 0);
    put_behind(cx);
    for (id, count) in [("L1", 1), ("L2", 2)] {
        if id == "L2" {
            server.post("lamps", None, from_the_maker("Which shade?", None));
        }
        answer_in(&server, id, "the browser page");
        until(cx, "it told", |_| node.sent().len() == count);
    }
    let has_read = app.read_with(cx, |a, _| {
        let mut asks = a.desks.iter().flat_map(|d| &d.asks);
        asks.any(|ask| ask.id == "L2")
    });
    assert!(!has_read, "the asks as they were read in front");
    let _ = std::fs::remove_dir_all(dir);
}

/// A Desk whose node lacks the session leaves the telling to the one whose
/// node has it, and offers him another session; his press after the other
/// told it sends nothing (ahjo-gno1).
#[gpui::test]
fn a_desk_without_the_session_leaves_it_to_the_one_that_has_it(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-lacks");
    let other = scratch("server-has");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", None));
    let projects = [("/work/lamps", "lamps", "lamps")];
    let lacks = FakeNode::start(&["bystander"], &projects);
    let has = FakeNode::start(&["lamp-maker"], &projects);
    let away = FakeNode {
        url: "http://127.0.0.1:1".into(),
        state: has.state.clone(),
    };
    let (two, cx) = open(&server, Some(&away), &other, cx);
    let (one, cx) = open(&server, Some(&lacks), &dir, cx);
    answer_in(&server, "L1", "ChatGPT");
    each_reads([&one, &two], cx);
    let words = offered(&one, cx);
    let gone = "L1 answered on ChatGPT, but lamp-maker is not on this node";
    assert!(words.starts_with(gone), "{words}");
    assert_eq!(untold(&server), ["L1"], "not taken");

    two.update(cx, |a, _| a.config.node = has.url.clone());
    until(cx, "the other telling it", |cx| {
        let again = Duration::from_millis(ahjo_app_desk::tokens::TELL_AGAIN_MS);
        cx.executor().advance_clock(again);
        has.sent().len() == 1
    });
    all_told(&server, cx);
    click(cx, "status-action");
    until(cx, "that it was told meanwhile", |cx| {
        one.read_with(cx, |a, cx| {
            let toast = a.frame.read(cx).toast.as_ref().map(|it| it.text.clone());
            toast.is_some_and(|words| words.contains("told meanwhile"))
        })
    });
    assert!(lacks.sent().is_empty() && lacks.launched().is_empty());
    assert_eq!(has.sent().len(), 1);
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(other);
}

/// Done is pressed, and while its check runs the job is sent back on the
/// browser page: its session is told of that once (ahjo-q8ns).
#[gpui::test]
fn a_job_answered_elsewhere_while_its_check_runs_is_told_once(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-check");
    let job = dir.join("work/fit the hood");
    for name in ["in", "out"] {
        std::fs::create_dir_all(job.join(name)).unwrap();
    }
    std::fs::write(job.join("wait"), "").unwrap();
    let check = "while [ -e \"$1/wait\" ]; do sleep 0.02; done\n\
                 echo '{\"ok\": true, \"summary\": \"1 lamp\"}'\n";
    std::fs::write(dir.join("check.sh"), check).unwrap();
    let at = dir.display();
    let desks = format!(
        "[desk]\nuser = \"Robin\"\n[desk.desks.lamps]\nname = \"Lamps\"\nprefix = \"L\"\n\
         repo = \"{at}\"\nwork = \"{at}/work\"\n\
         [desk.desks.lamps.hands]\ncheck = [\"sh\", \"check.sh\"]\n"
    );
    let server = Server::start(&dir, &desks);
    let ask = Draft {
        kind: Some("hands".into()),
        folder: Some(job.display().to_string()),
        ..from_the_maker("Fit the hood", None)
    };
    server.post("lamps", None, ask);
    let node = FakeNode::start(&["lamp-maker"], &[]);
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    show(&app, cx, "L1");
    app.update(cx, |a, cx| a.hands_done(cx));
    until(cx, "the check running", |cx| {
        app.read_with(cx, |a, _| {
            let check = a.current_ask().and_then(|ask| ask.check.as_ref());
            check.is_some_and(|check| check.running)
        })
    });
    server.call(&AskAnswer {
        verdict: wire::Verdict::SendBack,
        ..answered("L1", "the browser page")
    });
    until(cx, "it told", |_| node.sent().len() == 1);
    std::fs::remove_file(job.join("wait")).unwrap();
    until(cx, "the check over", |cx| {
        app.read_with(cx, |a, _| a.checking.is_empty())
    });
    settled(&app, cx, 1);
    assert_eq!(node.sent().len(), 1, "{:?}", node.sent());
    let toast = app.read_with(cx, |a, cx| {
        (a.frame.read(cx).toast.as_ref()).map(|it| it.text.clone())
    });
    assert!(!toast.is_some_and(|words| words.starts_with("Done")));
    let _ = std::fs::remove_dir_all(dir);
}

/// Two answers whose sessions do not run here are offered one after the
/// other. One he puts aside is not offered again, also not by the app started
/// anew on its settings file, where the other, left as it was, is. Their desk
/// keeps the telling for whoever has the session (ahjo-q8ns).
#[gpui::test]
fn an_offer_put_aside_is_not_made_again(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-aside");
    let server = Server::start(&dir, DESKS);
    for title in ["Which wood?", "Which shade?", "Which oil?"] {
        server.post("lamps", None, from_the_maker(title, None));
    }
    let projects = [("/work/lamps", "lamps", "lamps")];
    let node = FakeNode::start(&["bystander"], &projects);
    answer_in(&server, "L1", "ChatGPT");
    answer_in(&server, "L2", "ChatGPT");
    {
        let (app, cx) = open(&server, Some(&node), &dir, cx);
        let first = offered(&app, cx);
        app.update(cx, |a, cx| a.refresh_all(cx));
        settled(&app, cx, 2);
        assert_eq!(offered(&app, cx), first, "it stands until he acts");
        assert!(first.starts_with("L1 "), "{first}");
        click(cx, "status-close");
        let second = offered(&app, cx);
        assert!(second.starts_with("L2 "), "{second}");
        let file = dir.join("desk.json");
        until(cx, "it in the settings file", |cx| {
            cx.executor().advance_clock(Duration::from_secs(1));
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            text.contains("/lamps L1 r1")
        });
        // As when it is closed: it looks no more.
        app.update(cx, |a, _| a.config.tell_session = false);
    }
    assert_eq!(untold(&server), ["L1", "L2"], "their desk keeps both");

    let (app, cx) = open(&server, Some(&node), &dir, cx);
    let again = offered(&app, cx);
    assert!(again.starts_with("L2 "), "{again}");
    click(cx, "status-close");
    settled(&app, cx, 2);
    let said = app.read_with(cx, |a, cx| a.frame.read(cx).status_shown().cloned());
    assert!(said.is_none(), "{:?}", said.map(|said| said.text));

    // The session is there after all: it is told, and nothing kept of it.
    node.state.lock().unwrap().live.push("lamp-maker".into());
    app.update(cx, |a, cx| a.refresh_all(cx));
    until(cx, "both told", |_| node.sent().len() == 2);
    app.update(cx, |a, cx| a.refresh_all(cx));
    until(cx, "nothing kept aside", |cx| {
        app.read_with(cx, |a, _| a.config.aside.is_empty())
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// He closed the offer of another session: he is still told when the note, sent
/// once the session is back, may not have arrived (ahjo-5rhb).
#[gpui::test]
fn an_offer_put_aside_hides_no_later_doubt(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-aside-doubt");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", None));
    let projects = [("/work/lamps", "lamps", "lamps")];
    let node = FakeNode::start(&["bystander"], &projects);
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    answer_in(&server, "L1", "ChatGPT");
    offered(&app, cx);
    click(cx, "status-close");
    settled(&app, cx, 1);
    assert!(standing(&app, cx).is_none(), "it is closed");

    {
        let mut state = node.state.lock().unwrap();
        state.live.push("lamp-maker".into());
        state.loses_next = 1;
    }
    app.update(cx, |a, cx| a.refresh_all(cx));
    let words = offered(&app, cx);
    let doubt = "L1 is answered, but lamp-maker may not have been told: ";
    assert!(words.starts_with(doubt), "{words}");

    // Closed, this one is not made again either.
    click(cx, "status-close");
    app.update(cx, |a, cx| a.refresh_all(cx));
    settled(&app, cx, 1);
    assert!(standing(&app, cx).is_none(), "it is closed too");
    assert_eq!(node.sent().len(), 1, "{:?}", node.sent());
    let _ = std::fs::remove_dir_all(dir);
}

/// A node that goes on not listing all its sessions is not waited for in
/// silence: after some tries he is offered another session (ahjo-q8ns).
#[gpui::test]
fn a_node_that_cannot_list_every_session_is_said_after_a_while(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-partial");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", None));
    let projects = [("/work/lamps", "lamps", "lamps")];
    let node = FakeNode::start(&["bystander"], &projects);
    node.state.lock().unwrap().is_partial = true;
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    answer_in(&server, "L1", "ChatGPT");
    until(cx, "that it waits", |cx| {
        app.read_with(cx, |a, _| a.tells())
    });
    assert!(standing(&app, cx).is_none(), "not at once");
    let words = said_in_time(&app, cx);
    let away = "lamp-maker is not among the sessions this node could list";
    assert!(words.contains(away), "{words}");
    assert_eq!(untold(&server), ["L1"], "and it is still tried");

    // The session shows after all: it is told, and the offer goes. A press
    // that was on its way sends it to nobody else.
    let press = standing(&app, cx).unwrap().action.unwrap().1;
    node.state.lock().unwrap().live.push("lamp-maker".into());
    until(cx, "it told", |cx| {
        later(cx);
        node.sent().len() == 1
    });
    until(cx, "the offer gone", |cx| standing(&app, cx).is_none());
    cx.update(|window, cx| press(window, cx));
    until(cx, "that it was told meanwhile", |cx| {
        app.read_with(cx, |a, cx| {
            let toast = a.frame.read(cx).toast.as_ref().map(|it| it.text.clone());
            toast.is_some_and(|words| words.contains("told meanwhile"))
        })
    });
    assert_eq!(node.sent().len(), 1, "{:?}", node.sent());
    assert_eq!(node.sent()[0].0, "lamp-maker");
    assert!(node.launched().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

fn standing(app: &Entity<DeskApp>, cx: &mut VisualTestContext) -> Option<Said> {
    app.read_with(cx, |a, cx| a.frame.read(cx).status_shown().cloned())
}

/// Until the node was sent `count` notes. What could not be told is tried
/// again by the app's clock, which stands still in a test.
fn told(node: &FakeNode, cx: &mut VisualTestContext, count: usize) {
    until(cx, &format!("{count} told"), |cx| {
        later(cx);
        node.sent().len() == count
    });
}

/// Until the desk and the node are asked again.
fn later(cx: &mut VisualTestContext) {
    let again = Duration::from_millis(ahjo_app_desk::tokens::TELL_AGAIN_MS);
    cx.executor().advance_clock(again);
}

/// What the status line says once the node was asked some times.
fn said_in_time(app: &Entity<DeskApp>, cx: &mut VisualTestContext) -> String {
    let mut words = String::new();
    until(cx, "that he hears of it", |cx| {
        later(cx);
        words = standing(app, cx).map(|said| said.text).unwrap_or_default();
        !words.is_empty()
    });
    words
}

/// A node that does not answer, or does not say where an answer can go, is not
/// waited for in silence, and is still asked (ahjo-q8ns).
#[gpui::test]
fn a_silent_node_is_said_once_and_asked_on(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-silent");
    let server = Server::start(&dir, DESKS);
    for title in ["Which wood?", "Which shade?", "Which oil?"] {
        server.post("lamps", None, from_the_maker(title, None));
    }
    let projects = [("/work/lamps", "lamps", "lamps")];
    let node = FakeNode::start(&["lamp-maker"], &projects);
    let away = FakeNode {
        url: "http://127.0.0.1:1".into(),
        state: node.state.clone(),
    };
    let (app, cx) = open(&server, Some(&away), &dir, cx);
    answer_in(&server, "L1", "ChatGPT");
    let words = said_in_time(&app, cx);
    assert!(words.starts_with("L1 answered, but the session"), "{words}");
    assert!(words.contains("node did not answer"), "{words}");
    // Closed, it is not said again while the node stays silent.
    click(cx, "status-close");
    for _ in 0..3 {
        later(cx);
        std::thread::sleep(Duration::from_millis(100));
        cx.run_until_parked();
    }
    assert!(standing(&app, cx).is_none());
    app.update(cx, |a, _| a.config.node = node.url.clone());
    until(cx, "it told", |cx| {
        later(cx);
        node.sent().len() == 1
    });

    // Now the session is gone, and the node does not say where else.
    settled(&app, cx, 1);
    {
        let mut state = node.state.lock().unwrap();
        state.live = vec!["bystander".into()];
        state.fails_projects = true;
    }
    answer_in(&server, "L2", "ChatGPT");
    let words = said_in_time(&app, cx);
    assert!(words.contains("no projects now"), "{words}");
    node.state.lock().unwrap().fails_projects = false;
    until(cx, "the offer in its place", |cx| {
        later(cx);
        standing(&app, cx).is_some_and(|said| said.action.is_some())
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// He turns the telling off just as this app has taken one: it is told all the
/// same, for no other app will (ahjo-q8ns).
#[gpui::test]
fn a_telling_taken_is_told_though_he_turns_it_off(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-turned-off");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", None));
    let node = FakeNode::start(&["lamp-maker"], &[]);
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    settled(&app, cx, 0);
    answer_in(&server, "L1", "ChatGPT");
    // The desk has given it out, and the app has not heard so yet.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while telling(&server) != Some(wire::Telling::Held) && !untold(&server).is_empty() {
        assert!(std::time::Instant::now() < deadline, "never taken");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
    app.update(cx, |a, _| a.config.tell_session = false);
    until(cx, "it told", |_| node.sent().len() == 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// Some tries of the app, and time for the node to have heard them.
fn some_tries(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        later(cx);
        std::thread::sleep(Duration::from_millis(100));
        cx.run_until_parked();
    }
}

/// The session asks him something itself, which the Enter of a note would
/// answer in his name: the note waits until that is answered, of an answer
/// given elsewhere, which stays with the desk, as of one sent from here
/// (ahjo-q8ns).
#[gpui::test]
fn a_session_that_asks_is_told_once_that_is_answered(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-asking");
    let server = Server::start(&dir, DESKS);
    for title in ["Which wood?", "Which shade?", "Which oil?"] {
        server.post("lamps", None, from_the_maker(title, Some("$0")));
    }
    let node = FakeNode::start(&["lamp-maker"], &[]);
    node.state.lock().unwrap().asking = vec!["lamp-maker".into()];
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    answer_in(&server, "L1", "ChatGPT");
    until(cx, "that it waits", |cx| {
        app.read_with(cx, |a, _| a.tells())
    });
    some_tries(cx);
    assert_eq!(untold(&server), ["L1"], "not taken");
    assert!(node.sent().is_empty(), "{:?}", node.sent());
    show(&app, cx, "L2");
    app.update(cx, |a, _| a.draft_mut().unwrap().words = "Ash".into());
    // Sent at once, with no undo to wait out: the app's clock stands still
    // here, or what he hears would fade before it is looked for.
    app.update(cx, |a, cx| a.send(Verdict::Send, cx));
    until(cx, "that he hears it waits", |cx| {
        app.read_with(cx, |a, cx| {
            let toast = a.frame.read(cx).toast.as_ref().map(|it| it.text.clone());
            toast.is_some_and(|words| words.contains("L2 · lamp-maker is told once"))
        })
    });
    some_tries(cx);
    assert!(node.sent().is_empty(), "{:?}", node.sent());
    assert!(standing(&app, cx).is_none());
    assert!(app.read_with(cx, |a, _| a.outgoing.is_busy()));
    node.state.lock().unwrap().asking.clear();
    told(&node, cx, 2);
    settled(&app, cx, 2);
    let _ = std::fs::remove_dir_all(dir);
}

/// The question comes after the node listed its sessions, and the node refuses
/// the note: it is not told yet, and tried again without a failure on the
/// screen (ahjo-q8ns).
#[gpui::test]
fn a_note_refused_for_a_question_is_tried_again(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-asking-late");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", None));
    let node = FakeNode::start(&["lamp-maker"], &[]);
    {
        let mut state = node.state.lock().unwrap();
        state.asking = vec!["lamp-maker".into()];
        state.hides_asking = true;
    }
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    answer_in(&server, "L1", "ChatGPT");
    until(cx, "it refused", |cx| {
        later(cx);
        node.state.lock().unwrap().refused > 1
    });
    assert!(node.sent().is_empty(), "{:?}", node.sent());
    assert!(standing(&app, cx).is_none(), "it waits, and is not lost");
    node.state.lock().unwrap().asking.clear();
    told(&node, cx, 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// Several answers do not reach their sessions: each is named, and stands
/// until he has read it. One whose send got no answer may have arrived, and
/// is not said to be untold (ahjo-q8ns).
#[gpui::test]
fn each_answer_that_was_not_told_is_said_until_he_reads_it(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-untold-each");
    let server = Server::start(&dir, DESKS);
    for title in ["Which wood?", "Which shade?", "Which oil?"] {
        server.post("lamps", None, from_the_maker(title, None));
    }
    let projects = [("/work/lamps", "lamps", "lamps")];
    let node = FakeNode::start(&["lamp-maker"], &projects);
    node.state.lock().unwrap().deaf = vec!["lamp-maker".into()];
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    answer_in(&server, "L1", "ChatGPT");
    settled(&app, cx, 1);
    answer_in(&server, "L2", "ChatGPT");
    settled(&app, cx, 2);
    {
        let mut state = node.state.lock().unwrap();
        state.deaf.clear();
        state.loses_answers = true;
    }
    answer_in(&server, "L3", "ChatGPT");
    settled(&app, cx, 3);
    // One whose session is gone waits behind them to be offered.
    let gone = Draft {
        session: Some("shade-maker".into()),
        ..titled("Which lamp?")
    };
    server.post("lamps", None, gone);
    answer_in(&server, "L4", "ChatGPT");
    settled(&app, cx, 4);
    // Words of something else take their place, and only put them off.
    app.update(cx, |a, cx| a.fail("The desk is away", cx));
    let mut read: Vec<String> = vec![];
    for _ in 0..4 {
        until(cx, "the next words", |cx| {
            standing(&app, cx).is_some_and(|said| Some(&said.text) != read.last())
        });
        read.extend(standing(&app, cx).map(|said| said.text));
        click(cx, "status-close");
    }
    assert_eq!(read[0], "The desk is away");
    let said = [
        "L1 is answered, but lamp-maker was not told: ",
        "L2 is answered, but lamp-maker may not have been told: ",
        "L3 is answered, but lamp-maker may not have been told: ",
    ];
    for (read, said) in read[1..].iter().zip(said) {
        assert!(read.starts_with(said), "{read:?}");
    }
    let next = offered(&app, cx);
    assert!(next.starts_with("L4 "), "{next}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A tmux server that does not answer keeps its sessions in the node's list,
/// and a send there is refused: the telling is not taken until it answers
/// (ahjo-q8ns).
#[gpui::test]
fn a_session_on_a_server_that_does_not_answer_is_told_later(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-unlisted");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", None));
    let node = FakeNode::start(&["bystander", "lamp-maker"], &[]);
    {
        let mut state = node.state.lock().unwrap();
        state.is_partial = true;
        state.on_alice = vec!["lamp-maker".into()];
    }
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    answer_in(&server, "L1", "ChatGPT");
    until(cx, "that it waits", |cx| {
        app.read_with(cx, |a, _| a.tells())
    });
    some_tries(cx);
    assert_eq!(untold(&server), ["L1"], "not taken");
    assert!(standing(&app, cx).is_none());
    node.state.lock().unwrap().is_partial = false;
    told(&node, cx, 1);
    assert_eq!(node.sent()[0].0, "lamp-maker");
    let _ = std::fs::remove_dir_all(dir);
}

/// Sends his answer to ask `id` from the Desk.
fn sends(app: &Entity<DeskApp>, cx: &mut VisualTestContext, id: &str) {
    show(app, cx, id);
    app.update(cx, |a, _| a.draft_mut().unwrap().words = "Ash".into());
    app.update(cx, |a, cx| a.send(Verdict::Send, cx));
    after_undo(cx);
}

/// Sends his answer to L1, whose note cannot be told yet, and waits until he is
/// told so in `words`. The node lists its sessions only once the clock stands,
/// or those words could have come and gone.
fn sends_and_hears(
    app: &Entity<DeskApp>,
    node: &FakeNode,
    cx: &mut VisualTestContext,
    words: &str,
) {
    node.state.lock().unwrap().holds_lists = true;
    sends(app, cx, "L1");
    node.state.lock().unwrap().holds_lists = false;
    until(cx, words, |cx| {
        app.read_with(cx, |a, cx| {
            let toast = a.frame.read(cx).toast.as_ref().map(|it| it.text.clone());
            toast.is_some_and(|said| said.contains(words))
        })
    });
}

/// One try of the app more, which the node has heard.
fn next_try(node: &FakeNode, cx: &mut VisualTestContext) {
    let before = node.state.lock().unwrap().lists;
    until(cx, "the next try", |cx| {
        later(cx);
        node.state.lock().unwrap().lists > before
    });
    std::thread::sleep(Duration::from_millis(100));
    cx.run_until_parked();
}

/// A session asks for longer than a missing one is waited for, and then its
/// tmux server stalls: that wait is counted on its own (ahjo-7wo3).
#[gpui::test]
fn a_server_that_stalls_after_a_long_question_is_waited_for(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-asks-then-stalls");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", Some("$0")));
    let node = FakeNode::start(&["lamp-maker"], &[]);
    {
        let mut state = node.state.lock().unwrap();
        state.asking = vec!["lamp-maker".into()];
        state.on_alice = vec!["lamp-maker".into()];
    }
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    sends_and_hears(&app, &node, cx, "is told once what it asks you is answered");
    for _ in 0..ahjo_app_desk::tokens::TELL_TRIES {
        next_try(&node, cx);
    }
    {
        let mut state = node.state.lock().unwrap();
        state.asking.clear();
        state.is_partial = true;
    }
    next_try(&node, cx);
    assert!(standing(&app, cx).is_none());
    node.state.lock().unwrap().is_partial = false;
    told(&node, cx, 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// The node is away as he answers here, as while it is started anew: the note
/// waits for it, he hears so after some tries, and it is told in the end
/// (ahjo-7wo3).
#[gpui::test]
fn a_note_waits_for_a_node_that_is_away(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-note-away");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", Some("$0")));
    let node = FakeNode::start(&["lamp-maker"], &[]);
    node.state.lock().unwrap().fails_lists = usize::MAX;
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    sends_and_hears(
        &app,
        &node,
        cx,
        "L1 · lamp-maker is told once the node answers",
    );
    assert!(standing(&app, cx).is_none(), "not at once");
    let words = said_in_time(&app, cx);
    let waits = "L1 is answered, but lamp-maker is not told yet: no list now";
    assert!(words.starts_with(waits), "{words}");
    // Closed, it is not said again.
    click(cx, "status-close");
    next_try(&node, cx);
    assert!(standing(&app, cx).is_none());
    assert!(node.sent().is_empty());
    node.state.lock().unwrap().fails_lists = 0;
    told(&node, cx, 1);
    assert!(standing(&app, cx).is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// The agent that asked has quit, and its session is at a shell, which would
/// run a note: it is told nothing, and he is offered a session that runs one,
/// for an answer given elsewhere as for one sent from here (ahjo-umxu).
#[gpui::test]
fn a_note_never_goes_to_a_shell_an_agent_left(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-shell");
    let server = Server::start(&dir, DESKS);
    for title in ["Which wood?", "Which shade?"] {
        server.post("lamps", None, from_the_maker(title, Some("$0")));
    }
    let projects = [("/work/lamps", "lamps", "lamps")];
    let node = FakeNode::start(&["lamp-maker"], &projects);
    node.state.lock().unwrap().shells = vec!["lamp-maker".into()];
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    answer_in(&server, "L1", "ChatGPT");
    let words = offered(&app, cx);
    let quit = "L1 answered on ChatGPT, but lamp-maker runs no agent now";
    assert!(words.starts_with(quit), "{words}");
    assert_eq!(untold(&server), ["L1"], "not taken");
    click(cx, "status-close");
    settled(&app, cx, 1);

    sends(&app, cx, "L2");
    let words = offered(&app, cx);
    let quit = "L2 sent, but lamp-maker runs no agent now";
    assert!(words.starts_with(quit), "{words}");
    click(cx, "status-action");
    until(cx, "the launch", |_| node.launched().len() == 1);
    assert!(node.sent().is_empty(), "{:?}", node.sent());
    let _ = std::fs::remove_dir_all(dir);
}

/// The session he is offered instead has quit its agent too before he presses:
/// it is sent nothing, and he is offered what there is then (ahjo-umxu).
#[gpui::test]
fn a_session_offered_that_has_quit_since_is_sent_nothing(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-owner-shell");
    let server = Server::start(&dir, DESKS);
    for (title, session) in [
        ("Which wood?", "lamp-maker"),
        ("Which shade?", "shade-maker"),
    ] {
        let ask = Draft {
            session: Some(session.into()),
            ..titled(title)
        };
        server.post("lamps", None, ask);
    }
    let projects = [("/work/lamps", "lamps", "lamps")];
    let node = FakeNode::start(&["shade-maker"], &projects);
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    sends(&app, cx, "L1");
    let words = offered(&app, cx);
    assert!(words.contains("shade-maker works on"), "{words}");
    node.state.lock().unwrap().shells = vec!["shade-maker".into()];
    click(cx, "status-action");
    until(cx, "a new offer", |cx| {
        standing(&app, cx)
            .is_some_and(|said| said.action.is_some() && said.text.contains("no session works on"))
    });
    assert!(node.sent().is_empty(), "{:?}", node.sent());
    let _ = std::fs::remove_dir_all(dir);
}

/// The agent quits after the node's list was read: the node refuses the note,
/// and he is offered another session than that one, whatever the list says
/// still (ahjo-zj1r).
#[gpui::test]
fn an_agent_that_quits_as_its_note_is_sent_is_offered_for(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-quits");
    let server = Server::start(&dir, DESKS);
    for (title, session) in [
        ("Which wood?", "lamp-maker"),
        ("Which shade?", "shade-maker"),
    ] {
        let ask = Draft {
            session: Some(session.into()),
            ..titled(title)
        };
        server.post("lamps", None, ask);
    }
    let projects = [("/work/lamps", "lamps", "lamps")];
    let node = FakeNode::start(&["lamp-maker", "shade-maker"], &projects);
    {
        let mut state = node.state.lock().unwrap();
        state.shells = vec!["lamp-maker".into(), "shade-maker".into()];
        state.hides_shells = true;
    }
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    sends(&app, cx, "L1");
    let words = offered(&app, cx);
    let quit = "L1 sent, but lamp-maker runs no agent now";
    assert!(words.starts_with(quit), "{words}");
    assert!(words.contains("shade-maker works on"), "{words}");
    click(cx, "status-action");
    until(cx, "an offer without it", |cx| {
        standing(&app, cx)
            .is_some_and(|said| said.action.is_some() && said.text.contains("no session works on"))
    });
    assert!(node.sent().is_empty(), "{:?}", node.sent());
    let _ = std::fs::remove_dir_all(dir);
}

/// The agent quits with the note typed and before its Enter: once the node's
/// list has seen it, he is offered where the answer can go, and is not left
/// with a failure that leads nowhere (ahjo-zj1r).
#[gpui::test]
fn an_agent_that_quits_before_the_enter_is_offered_for(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-quits-late");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", None));
    let projects = [("/work/lamps", "lamps", "lamps")];
    let node = FakeNode::start(&["lamp-maker"], &projects);
    node.state.lock().unwrap().quits_at_enter = vec!["lamp-maker".into()];
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    sends(&app, cx, "L1");
    let words = offered(&app, cx);
    assert!(words.contains("lamp-maker runs no agent now"), "{words}");
    let unsure = "The note may have arrived all the same: the text is in the pane, unsent";
    assert!(words.contains(unsure), "{words}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A node older than `agent_only` cannot keep a note out of a shell: it is sent
/// none, he hears why, and its agent is told once the node is upgraded
/// (ahjo-zj1r).
#[gpui::test]
fn a_node_that_does_not_know_agent_only_is_sent_nothing(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-old-node");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", Some("$0")));
    let node = FakeNode::start(&["lamp-maker"], &[]);
    node.state.lock().unwrap().is_old = true;
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    sends_and_hears(&app, &node, cx, "is told once its node is upgraded");
    let words = said_in_time(&app, cx);
    assert!(words.contains("upgrade Ahjo there"), "{words}");
    assert!(node.sent().is_empty(), "{:?}", node.sent());
    node.state.lock().unwrap().is_old = false;
    told(&node, cx, 1);
    until(cx, "that it waits no more", |cx| {
        standing(&app, cx).is_none()
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// A node just started has not read what its sessions run: that is not taken
/// for an agent that has quit (ahjo-umxu).
#[gpui::test]
fn a_session_the_node_has_not_read_is_waited_for(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-unread");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", Some("$0")));
    let node = FakeNode::start(&["lamp-maker"], &[]);
    node.state.lock().unwrap().is_unread = true;
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    sends_and_hears(
        &app,
        &node,
        cx,
        "is told once the node can list all its sessions",
    );
    assert!(standing(&app, cx).is_none());
    node.state.lock().unwrap().is_unread = false;
    told(&node, cx, 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// tmux is started anew while a taken note waits, and another agent has the
/// session's id and name: it is told nothing, and he is offered where the
/// answer can go (ahjo-umxu).
#[gpui::test]
fn a_note_that_waits_is_not_for_the_next_session_of_its_id(cx: &mut gpui::TestAppContext) {
    let why = "lamp-maker is another session now";
    for tmux in [Some("$0"), None] {
        let dir = scratch("server-id-again");
        let server = Server::start(&dir, DESKS);
        server.post("lamps", None, from_the_maker("Which wood?", tmux));
        let projects = [("/work/lamps", "lamps", "lamps")];
        let node = FakeNode::start(&["lamp-maker"], &projects);
        let (app, cx) = open(&server, Some(&node), &dir, cx);
        {
            let mut state = node.state.lock().unwrap();
            state.asking = vec!["lamp-maker".into()];
            state.hides_asking = true;
        }
        answer_in(&server, "L1", "ChatGPT");
        until(cx, "it refused", |_| {
            std::mem::take(&mut node.state.lock().unwrap().refused) > 0
        });
        assert_eq!(untold(&server), ["L1"], "kept");
        {
            let mut state = node.state.lock().unwrap();
            state.asking.clear();
            state.is_anew = true;
        }
        let mut words = String::new();
        until(cx, "an offer", |cx| {
            later(cx);
            words = standing(&app, cx).map(|said| said.text).unwrap_or_default();
            !words.is_empty()
        });
        assert!(words.contains(why), "{words}");
        assert!(node.sent().is_empty(), "{:?}", node.sent());
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// The node cannot list the server of the session he sends the answer to: that
/// one is not taken for gone, and he can press again (ahjo-umxu).
#[gpui::test]
fn a_session_offered_that_is_not_listed_can_be_sent_to_again(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-owner-unlisted");
    let server = Server::start(&dir, DESKS);
    for (title, session) in [
        ("Which wood?", "lamp-maker"),
        ("Which shade?", "shade-maker"),
    ] {
        let ask = Draft {
            session: Some(session.into()),
            ..titled(title)
        };
        server.post("lamps", None, ask);
    }
    let projects = [("/work/lamps", "lamps", "lamps")];
    let node = FakeNode::start(&["shade-maker"], &projects);
    node.state.lock().unwrap().on_alice = vec!["shade-maker".into()];
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    sends(&app, cx, "L1");
    let words = offered(&app, cx);
    assert!(words.contains("shade-maker works on"), "{words}");
    node.state.lock().unwrap().is_partial = true;
    click(cx, "status-action");
    until(cx, "that it went nowhere", |cx| {
        standing(&app, cx).is_some_and(|said| said.text.contains("L1 went nowhere"))
    });
    assert!(node.sent().is_empty(), "{:?}", node.sent());
    node.state.lock().unwrap().is_partial = false;
    click(cx, "status-action");
    until(cx, "it sent", |_| node.sent().len() == 1);
    assert_eq!(node.sent()[0].0, "shade-maker");
    assert!(node.launched().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

/// Another session bears the name of the one that asked, as after a restart of
/// the machine: it is told nothing by itself, wherever he answered, and his
/// press sends it there (ahjo-gno1, ahjo-29rz).
#[gpui::test]
fn another_session_of_the_same_name_is_told_on_his_word_alone(cx: &mut gpui::TestAppContext) {
    for is_here in [false, true] {
        let dir = scratch(&format!("server-namesake-asked-{is_here}"));
        let server = Server::start(&dir, DESKS);
        server.post("lamps", None, from_the_maker("Which wood?", Some("$9")));
        let projects = [("/work/lamps", "lamps", "lamps")];
        let node = FakeNode::start(&["lamp-maker"], &projects);
        let (app, cx) = open(&server, Some(&node), &dir, cx);
        match is_here {
            true => sends(&app, cx, "L1"),
            false => answer_in(&server, "L1", "ChatGPT"),
        }
        let words = offered(&app, cx);
        assert!(
            words.contains("lamp-maker is another session now"),
            "{words}"
        );
        settled(&app, cx, 1);
        assert!(node.sent().is_empty(), "{:?}", node.sent());
        assert_eq!(untold(&server), ["L1"]);

        click(cx, "status-action");
        until(cx, "it sent", |_| node.sent().len() == 1);
        assert_eq!(node.sent()[0].0, "lamp-maker");
        assert!(node.launched().is_empty(), "no other is started");
        until(cx, "it told", |_| untold(&server).is_empty());
        app.update(cx, |a, _| a.config.tell_session = false);
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// An answer that comes while another is being told is told too, without
/// waiting for a later change (ahjo-gno1).
#[gpui::test]
fn an_answer_that_comes_while_another_is_told_is_told_too(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-while-telling");
    let server = Server::start(&dir, DESKS);
    for title in ["Which wood?", "Which shade?", "Which oil?"] {
        server.post("lamps", None, from_the_maker(title, Some("$0")));
    }
    let node = FakeNode::start(&["lamp-maker"], &[]);
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    settled(&app, cx, 0);
    let before = {
        let mut state = node.state.lock().unwrap();
        state.holds_lists = true;
        state.lists
    };
    answer_in(&server, "L1", "ChatGPT");
    until(cx, "the node asked what runs", |_| {
        node.state.lock().unwrap().lists > before
    });
    answer_in(&server, "L2", "ChatGPT");
    until(cx, "both answers read", |cx| {
        app.read_with(cx, |a, _| a.queue().len() == 1)
    });
    node.state.lock().unwrap().holds_lists = false;
    until(cx, "both told", |_| node.sent().len() == 2);
    settled(&app, cx, 2);
    all_told(&server, cx);
    let _ = std::fs::remove_dir_all(dir);
}

/// He answers L1 in a Desk app, which ends before it has told the session.
fn answered_in_an_app(server: &Server) {
    server.call(&AskAnswer {
        via: None,
        to_tell: true,
        ..answered("L1", "")
    });
}

/// The app that answered took the telling and ended: what the desk makes of
/// that once the app's minutes are over.
fn left_in_doubt(server: &Server) {
    answered_in_an_app(server);
    let taken = take(server);
    end(server, taken, wire::Outcome::Unsure);
    assert_eq!(telling(server), Some(wire::Telling::Unsure));
}

/// Another app takes the telling of L1.
fn take(server: &Server) -> String {
    take_again(server, None)
}

fn take_again(server: &Server, again: Option<String>) -> String {
    let taken = server.call(&wire::UntoldTake {
        desk: Some("lamps".into()),
        id: "L1".into(),
        round: 1,
        again,
    });
    assert!(taken.ask.is_some(), "it is to be had");
    taken.claim
}

fn end(server: &Server, claim: String, outcome: wire::Outcome) {
    let ended = server.call(&wire::UntoldEnd {
        desk: Some("lamps".into()),
        id: "L1".into(),
        claim,
        outcome,
        why: String::new(),
    });
    assert!(ended.ended);
}

/// The app he answered in ended before it sent a word: the next one tells the
/// session by itself, once, also when two run (ahjo-5rhb).
#[gpui::test]
fn an_answer_whose_app_ended_is_told_by_the_next(cx: &mut gpui::TestAppContext) {
    let (dir, other) = (scratch("server-ended"), scratch("server-ended-2"));
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", Some("$0")));
    server.post("lamps", None, titled("One that waits for him"));
    let node = FakeNode::start(&["lamp-maker"], &[]);
    // Both wait for the session, and hear at once that it can be told.
    node.state.lock().unwrap().asking = vec!["lamp-maker".into()];
    answered_in_an_app(&server);
    let (one, cx) = open(&server, Some(&node), &dir, cx);
    let (two, cx) = open(&server, Some(&node), &other, cx);
    for app in [&one, &two] {
        until(cx, "it waiting", |cx| app.read_with(cx, |a, _| a.tells()));
    }
    assert_eq!(telling(&server), Some(wire::Telling::Free));
    node.state.lock().unwrap().asking.clear();
    told(&node, cx, 1);
    for app in [&one, &two] {
        settled(app, cx, 1);
    }
    assert!(untold(&server).is_empty());
    let sent = node.sent();
    assert!(
        sent.len() == 1 && sent[0].0 == "lamp-maker" && sent[0].1.contains("L1 ("),
        "{sent:?}"
    );
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(other);
}

/// An app ended while it told a session, which may have heard: nobody tells it
/// again by themselves. He is asked, also by the app started anew, and it is
/// told when he says so (ahjo-5rhb).
#[gpui::test]
fn a_note_that_may_have_arrived_is_sent_again_only_on_his_word(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-doubt");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", Some("$0")));
    server.post("lamps", None, titled("One that waits for him"));
    let node = FakeNode::start(&["lamp-maker"], &[]);
    left_in_doubt(&server);
    for _ in 0..2 {
        let (app, cx) = open(&server, Some(&node), &dir, cx);
        let words = offered(&app, cx);
        let unsure = "L1 is answered, but lamp-maker may not have been told: the Desk that";
        assert!(words.starts_with(unsure), "{words}");
        // Other words take its place, and only put it off.
        app.update(cx, |a, cx| a.fail("The desk is away", cx));
        click(cx, "status-close");
        assert_eq!(offered(&app, cx), words);
        settled(&app, cx, 1);
        assert!(node.sent().is_empty(), "{:?}", node.sent());
        // As when it is closed: it looks no more.
        app.update(cx, |a, _| a.config.tell_session = false);
    }
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    offered(&app, cx);
    click(cx, "status-action");
    told(&node, cx, 1);
    all_told(&server, cx);
    settled(&app, cx, 1);
    assert!(standing(&app, cx).is_none());
    assert_eq!(node.sent().len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// A session that another app is telling is left to that one, until it says
/// that it sent nothing (ahjo-5rhb).
#[gpui::test]
fn a_session_that_another_app_tells_is_left_to_it(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-held");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", Some("$0")));
    server.post("lamps", None, titled("One that waits for him"));
    let node = FakeNode::start(&["lamp-maker"], &[]);
    answered_in_an_app(&server);
    let claim = take(&server);
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    some_tries(cx);
    assert!(node.sent().is_empty(), "{:?}", node.sent());
    assert!(standing(&app, cx).is_none());
    assert!(app.read_with(cx, |a, _| a.tells()), "it asks on");
    end(&server, claim, wire::Outcome::NotSent);
    told(&node, cx, 1);
    all_told(&server, cx);
    let _ = std::fs::remove_dir_all(dir);
}

/// An answer sent from an app waits on the desk while its session is busy, and
/// an app whose node lacks that session does not offer it elsewhere at once: the
/// one that sent it may be about to tell it (ahjo-5rhb).
#[gpui::test]
fn an_answer_another_app_sent_is_not_offered_at_once(cx: &mut gpui::TestAppContext) {
    let (dir, other) = (scratch("server-strange"), scratch("server-strange-2"));
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", Some("$1")));
    server.post("lamps", None, titled("One that waits for him"));
    let projects = [("/work/lamps", "lamps", "lamps")];
    let has = FakeNode::start(&["bystander", "lamp-maker"], &projects);
    has.state.lock().unwrap().asking = vec!["lamp-maker".into()];
    let lacks = FakeNode::start(&["bystander"], &projects);
    let (one, cx) = open(&server, Some(&has), &dir, cx);
    sends(&one, cx, "L1");
    until(cx, "it kept by the desk", |_| {
        telling(&server) == Some(wire::Telling::Free)
    });
    let (two, cx) = open(&server, Some(&lacks), &other, cx);
    each_reads([&one, &two], cx);
    until(cx, "its answer read", |cx| {
        two.read_with(cx, |a, _| a.queue().len() == 1 && a.tells())
    });
    until(cx, "it looked", |_| lacks.state.lock().unwrap().lists > 0);
    std::thread::sleep(Duration::from_millis(100));
    cx.run_until_parked();
    assert!(standing(&two, cx).is_none(), "offered at once");
    let words = said_in_time(&two, cx);
    assert!(words.contains("lamp-maker is gone"), "{words}");
    has.state.lock().unwrap().asking.clear();
    told(&has, cx, 1);
    all_told(&server, cx);
    assert!(lacks.sent().is_empty() && lacks.launched().is_empty());
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(other);
}

/// The word that a note of his arrived is lost: he can tell it again, and a
/// node that remembers it types nothing more (ahjo-5rhb).
#[gpui::test]
fn a_note_told_again_is_typed_once_by_a_node_that_knows_it(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-again");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", Some("$0")));
    let node = FakeNode::start(&["lamp-maker"], &[]);
    node.state.lock().unwrap().loses_answers = true;
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    sends(&app, cx, "L1");
    let words = offered(&app, cx);
    let unsure = "L1 is answered, but lamp-maker may not have been told: ";
    assert!(words.starts_with(unsure), "{words}");
    assert_eq!(telling(&server), Some(wire::Telling::Unsure));
    node.state.lock().unwrap().loses_answers = false;
    click(cx, "status-action");
    all_told(&server, cx);
    settled(&app, cx, 1);
    assert_eq!(node.sent().len(), 1, "{:?}", node.sent());
    assert!(standing(&app, cx).is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// The session that may have heard has ended, and another has its name: Tell
/// again is not for that one, which is offered nothing by itself (ahjo-5rhb).
#[gpui::test]
fn telling_again_is_not_for_another_session_of_the_name(cx: &mut gpui::TestAppContext) {
    // Sent from this app, and as an app started since finds it.
    for is_new in [false, true] {
        let dir = scratch(&format!("server-namesake-{is_new}"));
        let server = Server::start(&dir, DESKS);
        server.post("lamps", None, from_the_maker("Which wood?", Some("$0")));
        server.post("lamps", None, titled("One that waits for him"));
        let projects = [("/work/lamps", "lamps", "lamps")];
        let node = FakeNode::start(&["lamp-maker"], &projects);
        if is_new {
            left_in_doubt(&server);
        }
        node.state.lock().unwrap().loses_answers = !is_new;
        let (app, cx) = open(&server, Some(&node), &dir, cx);
        if !is_new {
            sends(&app, cx, "L1");
        }
        let words = offered(&app, cx);
        assert!(words.contains("may not have been told"), "{words}");
        let before = node.sent();
        {
            let mut state = node.state.lock().unwrap();
            (state.is_anew, state.loses_answers) = (true, false);
        }
        click(cx, "status-action");
        until(cx, "where else it can go", |cx| {
            standing(&app, cx).is_some_and(|said| said.text.contains("is another session now"))
        });
        settled(&app, cx, 1);
        assert_eq!(node.sent(), before);
        assert_eq!(telling(&server), Some(wire::Telling::Unsure));
        app.update(cx, |a, _| a.config.tell_session = false);
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// He says to tell it again while the session is busy, and another app does so
/// first and is not sure either: his word was not for that, and he is asked anew
/// (ahjo-5rhb).
#[gpui::test]
fn his_word_to_tell_it_again_is_for_the_doubt_he_saw(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-doubt-anew");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", Some("$0")));
    server.post("lamps", None, titled("One that waits for him"));
    let node = FakeNode::start(&["lamp-maker"], &[]);
    left_in_doubt(&server);
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    offered(&app, cx);
    let before = {
        let mut state = node.state.lock().unwrap();
        state.asking = vec!["lamp-maker".into()];
        state.lists
    };
    click(cx, "status-action");
    until(cx, "it waiting", |cx| {
        cx.run_until_parked();
        node.state.lock().unwrap().lists > before
    });
    std::thread::sleep(Duration::from_millis(100));
    cx.run_until_parked();
    let seen = first_untold(&server).unwrap().claim;
    let claim = take_again(&server, Some(seen));
    end(&server, claim, wire::Outcome::Unsure);
    node.state.lock().unwrap().asking.clear();
    later(cx);
    let words = offered(&app, cx);
    assert!(words.contains("may not have been told"), "{words}");
    assert!(node.sent().is_empty(), "{:?}", node.sent());
    click(cx, "status-action");
    told(&node, cx, 1);
    all_told(&server, cx);
    let _ = std::fs::remove_dir_all(dir);
}

/// Another answer takes the place of one that is being told, which fails: the
/// new one is told without his doing anything (ahjo-5rhb).
#[gpui::test]
fn an_answer_put_in_place_of_one_that_failed_is_told(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-replaced");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", Some("$0")));
    server.post("lamps", None, titled("One that waits for him"));
    let node = FakeNode::start(&["lamp-maker"], &[]);
    {
        let mut state = node.state.lock().unwrap();
        (state.holds_sends, state.loses_next) = (true, 1);
    }
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    answer_in(&server, "L1", "ChatGPT");
    let sending = || node.state.lock().unwrap().sending;
    until(cx, "the first on its way", |_| sending() == 1);
    let seen = server.ask("lamps", "L1").revision;
    server.call(&AskAnswer {
        revision: Some(seen),
        comment: "Ash after all".into(),
        ..answered("L1", "the browser page")
    });
    until(cx, "the second read", |cx| {
        app.read_with(cx, |a, _| {
            let mut asks = a.desks.iter().flat_map(|desk| &desk.asks);
            let ask = asks.find(|ask| ask.id == "L1");
            let answer = ask.and_then(|ask| ask.answer.as_ref());
            answer.is_some_and(|answer| answer.comment == "Ash after all")
        })
    });
    node.state.lock().unwrap().holds_sends = false;
    told(&node, cx, 2);
    all_told(&server, cx);
    settled(&app, cx, 1);
    let sent = node.sent();
    assert!(sent[1].1.contains("on the browser page"), "{sent:?}");
    assert!(standing(&app, cx).is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// His answer may have reached a session that is gone now, and nothing of it
/// reached the one he hands it to: when the first is back, it is still not told
/// again without his word (ahjo-5rhb).
#[gpui::test]
fn a_hand_over_that_failed_leaves_the_doubt(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-doubt-handed");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", None));
    let shade = Draft {
        session: Some("shade-maker".into()),
        ..titled("Which shade?")
    };
    server.post("lamps", None, shade);
    left_in_doubt(&server);
    let projects = [("/work/lamps", "lamps", "lamps")];
    let node = FakeNode::start(&["shade-maker"], &projects);
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    let words = offered(&app, cx);
    let doubt = "The note may have arrived all the same: the Desk that";
    assert!(words.contains(doubt), "{words}");
    {
        let mut state = node.state.lock().unwrap();
        state.shells = vec!["shade-maker".into()];
        state.live.push("lamp-maker".into());
    }
    click(cx, "status-action");
    until(cx, "an offer to tell its own again", |cx| {
        standing(&app, cx).is_some_and(|said| said.text.contains("lamp-maker may not have"))
    });
    assert_eq!(telling(&server), Some(wire::Telling::Unsure));
    assert!(node.sent().is_empty(), "{:?}", node.sent());
    let _ = std::fs::remove_dir_all(dir);
}

/// Drops the file at `path` on what `selector` names.
fn drop_on(cx: &mut VisualTestContext, selector: &'static str, path: &Path) {
    let position = centre(cx, selector);
    let paths = gpui::ExternalPaths(std::iter::once(path.to_owned()).collect());
    cx.simulate_event(gpui::FileDropEvent::Entered { position, paths });
    cx.simulate_event(gpui::FileDropEvent::Submit { position });
}

/// What is seen in the middle of the place `selector` names: whose place it
/// is, and how wide his picture there is, if it is one of his.
fn seen(
    app: &Entity<DeskApp>,
    cx: &mut VisualTestContext,
    selector: &'static str,
) -> (String, Option<f32>) {
    cx.run_until_parked();
    let at = cx.debug_bounds(selector).expect(selector).center();
    app.read_with(cx, |a, _| {
        let on = a.facing(Some(at)).expect("a picture");
        (on.item.media.id.clone(), on.his.then_some(on.natural.0))
    })
}

/// A picture file dropped on either of two compared pictures is compared in
/// its place, however they are compared, and goes with the answer
/// (ahjo-6368).
#[gpui::test]
fn a_picture_dropped_on_a_compared_one_stands_in_its_place(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-stand-in");
    let server = Server::start(&dir, DESKS);
    let shown = Draft {
        media: vec![server.picture("oak.png"), server.picture("ash.png")],
        ..titled("Which wood?")
    };
    server.post("lamps", None, shown);
    let (app, cx) = open(&server, None, &dir, cx);
    until(cx, "the ask", |cx| {
        app.read_with(cx, |a, _| a.queue().len() == 1)
    });
    show(&app, cx, "L1");
    let mut width = 40;
    for mode in [Compare::Swipe, Compare::Fade, Compare::Side] {
        app.update(cx, |a, cx| a.set_compare(mode, cx));
        for (place, media, fade) in [("drop-m1", "m1", 0.2), ("drop-m2", "m2", 0.8)] {
            app.update(cx, |a, cx| {
                a.view.fade = fade;
                cx.notify();
            });
            until(cx, "both pictures", |cx| {
                app.read_with(cx, |a, _| a.compared() == 2)
            });
            let before = seen(&app, cx, place);
            assert_eq!(before.0, media, "{mode:?}");
            width += 1;
            let file = dir.join(format!("mine-{width}.png"));
            image::RgbImage::new(width, 30).save(&file).unwrap();
            drop_on(cx, place, &file);
            let now = (media.to_owned(), Some(width as f32));
            until(cx, "his picture in its place", |cx| {
                app.read_with(cx, |a, _| a.compared() == 2) && seen(&app, cx, place) == now
            });
        }
    }
    let draft = app.read_with(cx, |a, _| a.draft());
    assert_eq!(draft.attachments.len(), 2, "one a place: {draft:?}");

    // The agent never showed them, so they take no marks.
    app.update(cx, |a, cx| a.set_tool(Tool::Pin, cx));
    click(cx, "drop-m2");
    app.update(cx, |a, cx| a.set_tool(Tool::Look, cx));
    assert!(app.read_with(cx, |a, _| a.marks().is_empty()));

    // One is taken out again, and the agent's stands there as before.
    let at = centre(cx, "drop-m1");
    cx.simulate_mouse_down(at, gpui::MouseButton::Right, gpui::Modifiers::none());
    cx.simulate_mouse_up(at, gpui::MouseButton::Right, gpui::Modifiers::none());
    click(cx, "menu-label-Take your picture out");
    assert_eq!(seen(&app, cx, "drop-m1"), ("m1".into(), None));

    app.update(cx, |a, cx| a.send(Verdict::Send, cx));
    after_undo(cx);
    until(cx, "the answer", |_| {
        server.ask("lamps", "L1").now.status == Status::Answered
    });
    let answer = server.ask("lamps", "L1").now.answer.unwrap();
    assert_eq!(answer.attachments.len(), 1);
    assert!(answer.attachments[0].name.ends_with(".png"));
    let _ = std::fs::remove_dir_all(dir);
}

/// An answer whose session has not heard says so once he closed the offer, and
/// a press there brings it back; told, it says nothing (ahjo-wc4q).
#[gpui::test]
fn an_answer_nobody_was_told_says_so_and_can_be_told(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-says-untold");
    let server = Server::start(&dir, DESKS);
    server.post("lamps", None, from_the_maker("Which wood?", None));
    let projects = [("/work/lamps", "lamps", "lamps")];
    let node = FakeNode::start(&["bystander"], &projects);
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    answer_in(&server, "L1", "ChatGPT");
    let first = offered(&app, cx);
    click(cx, "status-close");
    settled(&app, cx, 1);
    assert!(standing(&app, cx).is_none(), "it is closed");

    app.update(cx, |a, cx| {
        a.set_list(ahjo_app_desk::app::List::Answered, cx)
    });
    click(cx, "tell-now");
    assert_eq!(offered(&app, cx), first, "the offer is back");

    // The session runs again: the press tells it.
    node.state.lock().unwrap().live.push("lamp-maker".into());
    click(cx, "tell-now");
    until(cx, "it told", |_| node.sent().len() == 1);
    until(cx, "nothing more said", |cx| {
        cx.debug_bounds("untold").is_none() && untold(&server).is_empty()
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// Another answer's offer stands when he presses: his is offered in its place,
/// and the other after it (ahjo-wc4q).
#[gpui::test]
fn the_answer_he_presses_for_is_offered_first(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-pressed-first");
    let server = Server::start(&dir, DESKS);
    for title in ["Which wood?", "Which shade?", "Which oil?"] {
        server.post("lamps", None, from_the_maker(title, None));
    }
    let projects = [("/work/lamps", "lamps", "lamps")];
    let node = FakeNode::start(&["bystander"], &projects);
    answer_in(&server, "L1", "ChatGPT");
    answer_in(&server, "L2", "ChatGPT");
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    assert!(offered(&app, cx).starts_with("L1 "));
    settled(&app, cx, 2);
    app.update(cx, |a, cx| {
        let has_it = |d: &ahjo_app_desk::app::DeskState| d.asks.iter().any(|ask| ask.id == "L2");
        let d = a.desks.iter().position(has_it).unwrap();
        a.tell_now((d, "L2".into()), cx);
    });
    let words = offered(&app, cx);
    assert!(words.starts_with("L2 "), "{words}");
    settled(&app, cx, 2);
    click(cx, "status-close");
    let next = offered(&app, cx);
    assert!(next.starts_with("L1 "), "{next}");
    let _ = std::fs::remove_dir_all(dir);
}
