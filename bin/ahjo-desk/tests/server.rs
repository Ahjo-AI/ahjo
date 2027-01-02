//! The Desk on Ahjo Desk's own server: the desks of a home found from its
//! address, an answer with a file and marks, and a home that is away.

#[path = "support/home.rs"]
mod home;
mod support;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ahjo_app_desk::answer::Verdict;
use ahjo_app_desk::app::{DeskApp, List, Pic, Reach};
use ahjo_app_desk::desk::{self, Place, Unread};
use ahjo_app_desk::marks::Tool;
use ahjo_app_desk::model::{Compare, Mark, Stamp};
use ahjo_desk_contract::{Draft, DraftChoice, DraftDoc, DraftQuestion, Status, Tmux};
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

    let node = FakeNode::start(&["lamp-lead"]);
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
    until(cx, "the session told", |_| !server.told().is_empty());
    assert_eq!(server.told()[0].0, "$0", "whatever it is called now");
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

/// What no session was told of is read beside the asks, which wait for
/// nothing; those there at the start are said too, as one.
#[gpui::test]
fn the_asks_show_before_what_was_not_told_is_read(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-untold-late");
    let server = Server::start(&dir, DESKS);
    server.refuses(Some("it asks something"));
    for title in ["Which wood?", "Which wick?", "Which oil?"] {
        let session = Some("lamp-maker".into());
        let asked = Draft {
            session,
            ..titled(title)
        };
        let id = server.post("lamps", None, asked);
        if id != "L3" {
            let answer = json!({"desk": "lamps", "id": id, "round": 1, "verdict": "send back",
                "comment": "Oak", "to_tell": true});
            let answer = serde_json::to_vec(&answer).unwrap();
            let path = "/api/call/ask_answer";
            (server.send("POST", path, "application/json", &answer)).unwrap();
        }
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (stalls, behind) = (Arc::new(AtomicBool::new(true)), server.url.clone());
    let stalling = stalls.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let (stalling, behind) = (stalling.clone(), behind.clone());
            std::thread::spawn(move || {
                let mut stream = stream.unwrap();
                let Some((head, body)) = request(&stream) else {
                    return;
                };
                while head.contains("/untold_list ") && stalling.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                let _ = stream.write_all(&passed_on(&behind, &head, &body));
            });
        }
    });
    let (app, cx) = open_at(vec![Place::parse(&url)], None, &dir, true, cx);
    until(cx, "the asks", |cx| {
        app.read_with(cx, |a, _| {
            a.desks
                .iter()
                .any(|d| !d.asks.is_empty() && matches!(d.reach, Reach::Ok))
        })
    });
    assert_eq!(status(&app, cx), None);
    stalls.store(false, Ordering::SeqCst);
    until(cx, "what was not told", |cx| {
        status(&app, cx).is_some_and(|said| {
            said.contains("lamp-maker was not told") && said.ends_with(". 1 more under Answered")
        })
    });
    // He needs nobody told of the first. A second press at the same place,
    // before it is answered or after, leaves the other: it shows when asked.
    let typed = server.told().len();
    let first = status(&app, cx).unwrap();
    let at = centre(cx, "status-other");
    let press = |cx: &mut VisualTestContext| cx.simulate_click(at, gpui::Modifiers::none());
    press(cx);
    press(cx);
    let is_one_left = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        status(&app, cx).is_some_and(|said| said.ends_with("is not sent. 1 more was not told."))
    };
    until(cx, "what became of it", is_one_left);
    press(cx);
    std::thread::sleep(Duration::from_millis(300));
    assert!(is_one_left(cx), "{:?}", status(&app, cx));
    click(cx, "status-action");
    let next = status(&app, cx).unwrap();
    assert!(
        next != first && next.ends_with("it asks something"),
        "{next}"
    );
    click(cx, "status-other");
    until(cx, "none left", |cx| {
        cx.run_until_parked();
        status(&app, cx).is_some_and(|said| said.ends_with("stays saved and is not sent."))
    });
    assert_eq!(server.told().len(), typed);
    let _ = std::fs::remove_dir_all(dir);
}

/// An answer is saved whatever becomes of telling its session: what fails is
/// said once, and he has it told where he likes (ahjo-s8on4.4).
#[gpui::test]
fn a_session_that_was_not_told_is_said_once_and_told_by_hand(cx: &mut gpui::TestAppContext) {
    let dir = scratch("server-untold");
    let server = Server::start(&dir, DESKS);
    for title in ["Which wood?", "Which wick?"] {
        let session = Some("lamp-maker".into());
        let asked = Draft {
            session,
            ..titled(title)
        };
        server.post("lamps", None, asked);
    }
    server.refuses(Some("it asks something"));
    let node = FakeNode::start(&["lamp-maker", "bystander"]);
    let (app, cx) = open(&server, Some(&node), &dir, cx);
    show(&app, cx, "L1");
    cx.simulate_input("Oak");
    app.update(cx, |a, cx| a.send(Verdict::Send, cx));
    after_undo(cx);
    const SAID: &str = "Your answer to L1 is saved, but lamp-maker was not told: it asks something";
    until(cx, "that it was not told", |cx| {
        status(&app, cx).as_deref() == Some(SAID)
    });
    assert_eq!(server.ask("lamps", "L1").now.status, Status::Answered);

    // Put away, it is not said again: the answer itself says so.
    let refreshed = |cx: &mut VisualTestContext| {
        app.update(cx, |a, cx| a.refresh_all(cx));
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(10));
            cx.run_until_parked();
        }
    };
    app.update(cx, |a, cx| {
        let at = a.frame.read(cx).status_shown().unwrap().at;
        a.frame.update(cx, |f, cx| f.withdraw(at, cx));
        a.set_list(List::Answered, cx);
    });
    refreshed(cx);
    assert_eq!((status(&app, cx), server.told().len()), (None, 1));

    let pick = |cx: &mut VisualTestContext| {
        click(cx, "tell-now");
        until(cx, "the sessions", |cx| {
            cx.run_until_parked();
            cx.debug_bounds("discuss-$1").is_some()
        });
        click(cx, "discuss-$1");
    };
    pick(cx);
    assert_eq!(status(&app, cx).as_deref(), Some("Telling bystander…"));
    until(cx, "that the other was not either", |cx| {
        status(&app, cx).is_some_and(|said| said.contains("bystander was not either: it asks"))
    });
    server.refuses(None);
    until(cx, "the ways to deal with it", |cx| {
        cx.run_until_parked();
        cx.debug_bounds("tell-now").is_some() && cx.debug_bounds("tell-nobody").is_some()
    });
    pick(cx);
    until(cx, "it gone", |cx| {
        cx.run_until_parked();
        cx.debug_bounds("untold").is_none()
    });
    refreshed(cx);
    let told = server.told();
    let whom: Vec<&str> = told.iter().map(|(to, _)| &**to).collect();
    assert_eq!(whom, ["lamp-maker", "bystander", "bystander"]);
    assert!(told[2].1.contains("Oak"), "{told:?}");
    assert!(cx.debug_bounds("untold").is_none());
    let _ = std::fs::remove_dir_all(dir);
}
