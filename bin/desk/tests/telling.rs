//! The line that tells a session of the answer to its ask: typed once by
//! `ahjo`, and kept for the user when it did not arrive (ahjo-s8on4.4).
#![cfg(unix)]

mod home;

use ahjo_core::Error;
use ahjo_desk_contract::{
    AskAnswer, AskShow, AskTake, Status, Tmux, UntoldDrop, UntoldList, UntoldTell, Verdict,
};
use home::Home;

fn lamps() -> Home {
    let home = Home::new("");
    home.swarm();
    home
}

fn ask(home: &Home, more: &[&str]) {
    let words = ["ask", "--bead", "oil-1", "--title", "Which oil?"];
    home.desk(&[&words[..], more].concat());
}

/// Answers `id`, as from an app, or on `via`.
fn answer(home: &Home, id: &str, via: Option<&str>) {
    home.call(&AskAnswer {
        desk: None,
        id: id.into(),
        round: 1,
        revision: None,
        stored: 0,
        verdict: Verdict::SendBack,
        options: Vec::new(),
        comment: "Lamp oil,\nnot olive".into(),
        answers: Default::default(),
        attachments: Vec::new(),
        marks: None,
        via: via.map(str::to_owned),
        to_tell: via.is_none(),
    })
    .unwrap();
}

/// The asks whose session was not told, and why.
fn untold(home: &Home) -> Vec<(String, String)> {
    let listed = home.call(&UntoldList { desk: None }).unwrap();
    let pair = |it: ahjo_desk_contract::Untold| (it.id, it.why);
    listed.asks.into_iter().map(pair).collect()
}

fn tell(home: &Home, id: &str, session: &str) -> Result<(), Error> {
    let asked = UntoldTell {
        desk: None,
        id: id.into(),
        session: session.into(),
        created: Some(7),
    };
    home.call(&asked).map(drop)
}

const MAKER: [&str; 2] = ["--session", "lamp-maker"];

#[test]
fn an_answer_types_one_line_once_wherever_it_was_given() {
    let home = lamps();
    let server = home.serve();
    let given = [None, Some("the browser page"), Some("ChatGPT")];
    for (at, via) in given.into_iter().enumerate() {
        ask(&home, &MAKER);
        answer(&home, &format!("Q{}", at + 1), via);
    }
    // Whoever records one in a terminal tells of it, and nobody asked here.
    ask(&home, &MAKER);
    answer(&home, "Q4", Some(ahjo_desk_contract::COMMAND_LINE));
    ask(&home, &[]);
    answer(&home, "Q5", None);
    home.until("three told", || home.typed().len() >= 3);
    drop(server);
    let _server = home.serve();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let mut told = home.typed();
    told.sort();
    assert_eq!(told.len(), 3, "{told:?}");
    for (at, line) in told.iter().enumerate() {
        let starts = format!("session send lamp-maker [from Ahjo Desk] Q{}", at + 1);
        assert!(line.starts_with(&starts), "{line}");
        assert!(line.contains("Lamp oil, not olive"), "{line}");
        assert!(
            line.ends_with("--agent-only --wait-for-draft --json"),
            "{line}"
        );
    }
    assert_eq!(untold(&home), []);
}

#[test]
fn a_line_that_did_not_arrive_waits_for_the_user_alone() {
    let home = lamps();
    home.fails(
        "no_session",
        "no session named lamp-maker; ahjo session list shows them",
    );
    let server = home.serve();
    for id in ["Q1", "Q2", "Q3"] {
        ask(&home, &MAKER);
        answer(&home, id, None);
    }
    let why = "its session has ended".to_owned();
    let all = ["Q1", "Q2", "Q3"].map(|id| (id.to_owned(), why.clone()));
    home.until("each to have failed", || untold(&home).len() == 3);
    drop(server);
    let _server = home.serve();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let mut kept = untold(&home);
    kept.sort();
    assert_eq!((kept, home.typed().len()), (all.to_vec(), 3));
    let desk = None;
    let id = "Q1".into();
    let saved = home.call(&AskShow { desk, id }).unwrap();
    assert_eq!(saved.now.status, Status::Answered);

    // By hand it is tried once too, in the session he chose.
    home.fails("pane_input_blocked", "it asks something");
    let refused = tell(&home, "Q1", "carpenter").unwrap_err();
    assert_eq!(
        (&*refused.code, &*refused.message),
        ("not_told", "it asks something")
    );
    let why = "carpenter was not either: it asks something".to_owned();
    assert!(untold(&home).contains(&("Q1".into(), why)));
    std::fs::remove_file(home.dir.path().join("ahjo-fails")).unwrap();
    tell(&home, "Q1", "carpenter").unwrap();
    let line = home.typed().pop().unwrap();
    assert!(
        line.starts_with("session send carpenter [from Ahjo Desk] Q1"),
        "{line}"
    );
    assert!(line.contains("--created 7"), "{line}");
    assert_eq!(
        tell(&home, "Q1", "carpenter").unwrap_err().code,
        "not_untold"
    );

    // An agent that asks again has read the answer.
    ask(&home, &["--session", "lamp-maker", "--round", "Q2"]);
    let left: Vec<String> = untold(&home).into_iter().map(|(id, _)| id).collect();
    assert_eq!((left, home.typed().len()), (vec!["Q3".to_owned()], 5));
}

/// The session that takes an ask over hears the answer that reached nobody,
/// once, in the pane its agent works in.
#[test]
fn an_answer_that_reached_nobody_is_told_to_who_takes_the_ask() {
    let home = lamps();
    home.fails("no_session", "gone");
    let _server = home.serve();
    ask(&home, &MAKER);
    answer(&home, "Q1", None);
    home.until("it to have failed", || untold(&home).len() == 1);
    std::fs::remove_file(home.dir.path().join("ahjo-fails")).unwrap();
    let take = ["take", "Q1", "--session", "carpenter"];
    let said = home.desk(&take);
    assert!(
        said.contains("User has answered, and the Desk tells it now"),
        "{said}"
    );
    home.until("the carpenter told", || home.typed().len() == 2);
    assert!(home.typed()[1].starts_with("session send carpenter "));
    home.until("it to be over", || {
        !home.desk(&take).contains("tells it now")
    });
    assert_eq!(untold(&home), []);

    // One that is being told in the other session is told in this one.
    home.file("ahjo-hangs", "");
    ask(&home, &MAKER);
    answer(&home, "Q2", None);
    home.until("it being typed", || {
        home.typed().iter().any(|it| it.contains("Q2"))
    });
    let before = home.typed().len();
    let taken = home.call(&AskTake {
        desk: None,
        ids: vec!["Q2".into()],
        session: "carpenter".into(),
        tmux: Some(Tmux {
            socket: "/tmp/t".into(),
            id: "$4".into(),
            created: 5,
            pane: "%6".into(),
        }),
    });
    let taken = taken.unwrap();
    assert_eq!(
        (taken.told, taken.told_twice),
        (vec!["Q2".to_owned()], vec!["Q2".to_owned()])
    );
    home.until("the carpenter told", || home.typed().len() > before);
    let line = home.typed().pop().unwrap();
    assert!(line.starts_with("session send $4 "), "{line}");
    assert!(line.ends_with("--created 5 --pane 6"), "{line}");
    std::fs::remove_file(home.dir.path().join("ahjo-hangs")).unwrap();
}

/// The app is closed, or its connection ends, while it has a session told.
#[test]
fn a_line_sent_by_hand_is_recorded_though_who_asked_is_gone() {
    use std::io::Write;
    let home = lamps();
    home.fails("no_session", "gone");
    let _server = home.serve();
    ask(&home, &MAKER);
    answer(&home, "Q1", None);
    home.until("it to have failed", || untold(&home).len() == 1);
    home.file("ahjo-hangs", "");
    let at = std::fs::read_to_string(home.config().join("data/listen")).unwrap();
    let at = at
        .trim()
        .trim_start_matches("http://")
        .trim_end_matches('/');
    let body = r#"{"id":"Q1","session":"carpenter"}"#;
    let mut app = std::net::TcpStream::connect(at).unwrap();
    write!(
        app,
        "POST /api/call/untold_tell HTTP/1.1\r\nHost: {at}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    home.until("it being typed", || home.typed().len() == 2);
    drop(app);
    std::thread::sleep(std::time::Duration::from_millis(300));
    std::fs::remove_file(home.dir.path().join("ahjo-hangs")).unwrap();
    home.until("its end recorded", || {
        untold(&home)
            .iter()
            .any(|(_, why)| why.starts_with("carpenter was not either"))
    });
}

#[test]
fn a_session_is_told_one_answer_at_a_time_and_holds_up_no_other() {
    let home = lamps();
    home.file("ahjo-hangs", "");
    let _server = home.serve();
    for (id, session) in [
        ("Q1", "lamp-maker"),
        ("Q2", "lamp-maker"),
        ("Q3", "carpenter"),
    ] {
        ask(&home, &["--session", session]);
        answer(&home, id, None);
    }
    home.until("the carpenter told", || {
        home.typed().iter().any(|it| it.contains("Q3"))
    });
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(home.typed().len(), 2, "{:?}", home.typed());
    std::fs::remove_file(home.dir.path().join("ahjo-hangs")).unwrap();
    home.until("the other told", || home.typed().len() == 3);
}

/// What waits for its session's turn is not typed once it stands no more.
#[test]
fn an_answer_that_moved_on_while_it_waited_its_turn_is_not_typed() {
    let home = lamps();
    home.file("ahjo-hangs", "");
    let _server = home.serve();
    for id in ["Q1", "Q2", "Q3", "Q4"] {
        ask(&home, &MAKER);
        answer(&home, id, None);
        home.until("the first being typed", || !home.typed().is_empty());
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    home.desk(&["take", "Q2", "--session", "carpenter"]);
    home.until("the carpenter told", || home.typed().len() == 2);
    home.desk(&["close", "Q3"]);
    answer(&home, "Q4", None);
    std::fs::remove_file(home.dir.path().join("ahjo-hangs")).unwrap();
    home.until("the new answer told", || {
        home.typed().iter().any(|it| it.contains("Q4"))
    });
    std::thread::sleep(std::time::Duration::from_millis(300));
    let typed = home.typed();
    let of = |id: &str| typed.iter().filter(|it| it.contains(id)).count();
    assert_eq!(
        [of("Q1"), of("Q2"), of("Q3"), of("Q4")],
        [1, 1, 0, 1],
        "{typed:?}"
    );
    assert_eq!(untold(&home), []);
}

/// He needs nobody told: that one goes, and nothing is typed.
#[test]
fn an_answer_nobody_needs_to_hear_of_waits_no_longer() {
    let home = lamps();
    home.fails("no_session", "gone");
    let _server = home.serve();
    for id in ["Q1", "Q2"] {
        ask(&home, &MAKER);
        answer(&home, id, None);
    }
    home.until("both to have failed", || untold(&home).len() == 2);
    let listed = home.call(&UntoldList { desk: None }).unwrap().asks;
    let one = listed.iter().find(|it| it.id == "Q1").unwrap();
    let drops = |line| {
        let (desk, id) = (None, "Q1".into());
        home.call(&UntoldDrop { desk, id, line }).unwrap();
        untold(&home).len()
    };
    assert_eq!(drops(one.line + 9), 2, "another answer's line");
    assert_eq!(drops(one.line), 1);
    assert_eq!(drops(one.line), 1, "once more changes nothing");
    assert_eq!((&*untold(&home)[0].0, home.typed().len()), ("Q2", 2));
    let (desk, id) = (None, "Q1".into());
    let saved = home.call(&AskShow { desk, id }).unwrap();
    assert_eq!(saved.now.status, Status::Answered);
}

#[test]
fn a_line_the_desk_stopped_in_may_have_arrived() {
    let home = lamps();
    home.file("ahjo-hangs", "");
    let server = home.serve();
    ask(&home, &MAKER);
    answer(&home, "Q1", None);
    home.until("it being typed", || !home.typed().is_empty());
    assert_eq!(untold(&home), [], "nothing failed yet");
    drop(server);
    std::fs::remove_file(home.dir.path().join("ahjo-hangs")).unwrap();
    let _server = home.serve();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let kept = untold(&home);
    assert!(kept[0].1.contains("may have been told"), "{kept:?}");
    assert_eq!(home.typed().len(), 1);
}

#[test]
fn where_no_swarm_runs_nobody_is_told_and_nothing_said() {
    let home = lamps();
    std::fs::remove_file(home.dir.path().join(".config/ahjo/node")).unwrap();
    let server = home.serve();
    ask(&home, &MAKER);
    answer(&home, "Q1", None);
    std::thread::sleep(std::time::Duration::from_millis(300));
    drop(server);
    // Nor is it told later, of an answer long read.
    home.swarm();
    let _server = home.serve();
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!((home.typed(), untold(&home)), (vec![], vec![]));
}
