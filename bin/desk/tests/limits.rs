//! What a desk stays able to do when it holds the years of work of a whole
//! workspace: ten desks of 2,000 asks. A release build is held to the limits
//! themselves, as `cargo nextest run --release -p desk --test limits`; a
//! debug build, on any machine, to ten times them, which a change of order
//! does not pass. What else runs there slows a call now and then, so a debug
//! build tries a slow call again and holds the best time: it catches a desk
//! that has become slow at something every time. One slow only sometimes, or
//! only the first time, shows in the first tries' p95, which is printed, and
//! fails a release build, which tries each call once.
#![cfg(unix)]

mod home;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ahjo_core::TypedCommand;
use ahjo_desk_contract::{
    AskAnswer, AskCreate, AskList, AskShow, AskWait, DeskWait, Draft, DraftChoice, DraftDoc,
    DraftQuestion, Verdict,
};
use ahjo_desk_engine::{Desk, DraftAnswer, Seen, Store};
use ahjo_node_kit::product::{DESK, Instance};
use home::{Home, PATIENCE, http};

const DESKS: usize = 10;
const ASKS: usize = 2_000;

/// How much longer than its limit a thing may take here.
const MARGIN: u32 = if cfg!(debug_assertions) { 10 } else { 1 };

/// How often a call that took longer than that is tried, for its best time.
const TRIES: usize = if cfg!(debug_assertions) { 5 } else { 1 };

const WORDS: &str = "The lamp by the gate burns low after dusk, and who comes late walks the \
                     last of the path by feel. ";

fn key(desk: usize) -> String {
    format!("yard-{desk}")
}

fn prefix(desk: usize) -> String {
    format!("Y{}", char::from(b'A' + u8::try_from(desk).unwrap()))
}

/// The same ask for the same number, of every shape that fits: choices,
/// grilling rounds and documents to mark.
fn draft(n: usize) -> Draft {
    let choice = |name: &str| DraftChoice {
        name: Some(name.into()),
        why: Some(WORDS.into()),
        ..DraftChoice::default()
    };
    let question = |at: usize| DraftQuestion {
        title: Some(format!("Part {at} of {n}")),
        question: Some(WORDS.repeat(3)),
        options: vec![choice("Oak"), choice("Ash")],
        ..DraftQuestion::default()
    };
    let mut draft = Draft {
        bead: Some(format!("lamps-{}", n / 4)),
        title: Some(format!("Which lamp for post {n}")),
        question: Some(WORDS.repeat(2 + n % 9)),
        recommend: Some(WORDS.into()),
        ..Draft::default()
    };
    match n % 10 {
        0 => {
            draft.doc = Some(DraftDoc {
                text: Some(format!("# Post {n}\n\n{}", WORDS.repeat(200))),
                ..DraftDoc::default()
            });
        }
        1 | 2 => draft.questions = (1..=6).map(question).collect(),
        _ => draft.options = ["Oak", "Ash", "Elm"].map(choice).into(),
    }
    draft
}

/// What answers the ask with that number.
fn verdict(n: usize) -> Verdict {
    match draft(n).questions.is_empty() {
        true => Verdict::Accept,
        false => Verdict::Grill,
    }
}

/// Fills `data` with the desks' asks: one in five has had a second round, and
/// all but one in fifty are answered.
fn fill(data: &Path, desks: usize, asks: usize) {
    // In memory first: as many writes, each synced, would take minutes.
    let fast = tempfile::tempdir_in(match Path::new("/dev/shm").is_dir() {
        true => Path::new("/dev/shm"),
        false => data,
    })
    .unwrap();
    let all = (0..desks).map(|desk| Desk {
        key: key(desk),
        name: key(desk),
        prefix: prefix(desk),
        first: 1,
        jobs: None,
        tells_beads: false,
        tells_brain: false,
    });
    let store = Store::open(fast.path(), all.collect()).unwrap();
    for desk in 0..desks {
        for n in 1..=asks {
            let key = key(desk);
            let ask = store.post(&key, draft(n), None).unwrap();
            if n % 5 == 0 {
                store.post(&key, draft(n), Some(&ask.id)).unwrap();
            }
            if n % 50 != 0 {
                let answer = DraftAnswer {
                    by: "Robin".into(),
                    via: None,
                    verdict: verdict(n),
                    options: Vec::new(),
                    comment: WORDS.into(),
                    answers: BTreeMap::new(),
                    attachments: Vec::new(),
                };
                (store.answer(&key, &ask.id, Seen::default(), answer, None)).unwrap();
            }
        }
    }
    drop(store);
    for file in std::fs::read_dir(fast.path()).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), data.join(file.file_name())).unwrap();
    }
}

/// A home with such desks in it, its server not yet started.
fn filled(desks: usize, asks: usize) -> Home {
    let sections: String = (0..desks)
        .map(|desk| {
            format!(
                "[desk.desks.{}]\nprefix = \"{}\"\n",
                key(desk),
                prefix(desk)
            )
        })
        .collect();
    let home = Home::new(&sections);
    let data = home.config().join("data");
    std::fs::create_dir(&data).unwrap();
    fill(&data, desks, asks);
    home
}

fn instance(home: &Home) -> Instance {
    Instance::find(DESK, home.config().join("main.toml").to_str()).unwrap()
}

fn answer(desk: &str, id: &str, n: usize, comment: &str) -> AskAnswer {
    AskAnswer {
        desk: Some(desk.into()),
        id: id.into(),
        round: 1,
        stored: 0,
        revision: None,
        verdict: verdict(n),
        options: Vec::new(),
        comment: comment.into(),
        answers: BTreeMap::new(),
        attachments: Vec::new(),
        marks: None,
        via: None,
        to_tell: false,
    }
}

fn create(desk: &str, n: usize) -> AskCreate {
    AskCreate {
        desk: Some(desk.into()),
        ask: draft(n),
        round_of: None,
    }
}

/// Holds `what` to its `limit`: of `calls` calls, 95 of 100 are under it.
/// `took` makes the call with that number and says how long it took.
async fn hold(what: &str, limit: Duration, calls: usize, took: impl AsyncFn(usize) -> Duration) {
    let most = limit * MARGIN;
    let may_pass = calls - (calls * 95).div_ceil(100);
    let (mut best, mut first, mut again, mut slow) = (Vec::new(), Vec::new(), 0, 0);
    for n in 0..calls {
        let mut time = took(n).await;
        first.push(time);
        for _ in 1..TRIES {
            if time < most {
                break;
            }
            again += 1;
            time = time.min(took(n).await);
        }
        slow += usize::from(time >= most);
        assert!(
            slow <= may_pass,
            "{what}: {slow} of {} calls took over {most:?} each time, the last {time:.1?}",
            n + 1
        );
        best.push(time);
    }
    best.sort();
    first.sort();
    let at95 = (calls * 95).div_ceil(100) - 1;
    let (p95, first95) = (best[at95], first[at95]);
    let (middle, last) = (best[calls / 2], best[calls - 1]);
    println!(
        "{what}: p50 {middle:.1?}, p95 {p95:.1?}, most {last:.1?}, limit {limit:?}, {again} tried again, first tries' p95 {first95:.1?}"
    );
    assert!(p95 < most, "{what}: p95 is {p95:.1?}");
}

/// The answer to `request`, and how long it took.
async fn timed<C: TypedCommand>(instance: &Instance, request: C) -> (Duration, C::Output) {
    let started = Instant::now();
    let done = instance.call(&request).await.unwrap();
    (started.elapsed(), done)
}

#[test]
fn ten_desks_of_two_thousand_asks_answer_within_the_limits() {
    let home = filled(DESKS, ASKS);
    let (fast, second) = (Duration::from_millis(50), Duration::from_secs(1));

    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(hold("the server is ready", second, 5, async |_| {
        let _ = std::fs::remove_file(home.config().join("data/listen"));
        let started = Instant::now();
        let _server = home.until_it_answers(&["show", "YA1", "--project", "yard-0"]);
        started.elapsed()
    }));

    let _server = home.serve_on("yard-0");
    let instance = instance(&home);
    runtime.block_on(async {
        hold("a desk is listed", fast, 40, async |n| {
            let list = AskList {
                desk: Some(key(n % DESKS)),
                ..AskList::default()
            };
            let (time, listed) = timed(&instance, list).await;
            assert_eq!(listed.asks.len(), ASKS);
            time
        })
        .await;

        hold("an ask is posted", fast, 200, async |n| {
            timed(&instance, create(&key(n % DESKS), n)).await.0
        })
        .await;
        hold("an ask is answered", fast, 200, async |n| {
            let desk = key(n % DESKS);
            let id = instance.call(&create(&desk, n)).await.unwrap().ask.id;
            timed(&instance, answer(&desk, &id, n, "Oak, then."))
                .await
                .0
        })
        .await;

        hold("a waiting agent wakes", second, 20, async |n| {
            let desk = key(n % DESKS);
            let id = instance.call(&create(&desk, n)).await.unwrap().ask.id;
            let wait = AskWait {
                desk: Some(desk.clone()),
                id: id.clone(),
                seconds: None,
                checked: false,
            };
            let waiting = instance.clone();
            let waiter = tokio::spawn(async move {
                let ask = waiting.call(&wait).await.unwrap();
                (Instant::now(), ask)
            });
            // Long enough that it waits.
            tokio::time::sleep(Duration::from_millis(100)).await;
            (instance.call(&answer(&desk, &id, n, "Ash.")))
                .await
                .unwrap();
            let answered = Instant::now();
            let (at, ask) = waiter.await.unwrap();
            assert!(ask.now.answer.is_some());
            at.saturating_duration_since(answered)
        })
        .await;
    });
}

/// Says that it is over when it goes, also when what it was made for panics:
/// the scope waits for its threads either way.
struct Ends<'a>(&'a AtomicBool);

impl Drop for Ends<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Twenty commands at a time, a browser and the app, while the server is
/// killed. `AHJO_DESK_MIXED_SECONDS` is how long it lasts.
#[test]
fn what_was_acknowledged_outlives_every_kill_under_mixed_use() {
    let lasts: u64 = std::env::var("AHJO_DESK_MIXED_SECONDS")
        .map_or(6, |seconds| seconds.parse().expect("a number of seconds"));
    let home = filled(2, 200);
    let (is_over, taken) = (AtomicBool::new(false), AtomicUsize::new(0));
    let started = Instant::now();
    let mut kills = 0_u64;
    let kept: Vec<(String, String, String, bool)> = std::thread::scope(|scope| {
        let (home, is_over, taken) = (&home, &is_over, &taken);
        let ends = Ends(is_over);
        let mut server = home.serve_on("yard-0");
        let commands: Vec<_> = (0..20)
            .map(|agent| {
                scope.spawn(move || {
                    let desk = key(agent % 2);
                    let mut kept = Vec::new();
                    for n in 0.. {
                        if is_over.load(Ordering::Acquire) {
                            break;
                        }
                        let on = ["--project", &desk];
                        let title = format!("agent {agent} ask {n}");
                        let post = ["ask", "--bead", "lamps-1", "--title", &title];
                        let (out, _, code) = home.run(&[&post[..], &on].concat());
                        if code != 0 {
                            continue;
                        }
                        let id = out.split(' ').next().unwrap().to_owned();
                        let answer = ["answer", &id, "--round", "1", "--comment", &title];
                        let is_answered = home.run(&[&answer[..], &on].concat()).2 == 0;
                        taken.fetch_add(1, Ordering::AcqRel);
                        kept.push((desk.clone(), id, title, is_answered));
                    }
                    kept
                })
            })
            .collect();
        // The app lists and follows, a browser reads: whatever a kill does to
        // them, they go on when the server is back.
        scope.spawn(move || {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            let instance = instance(home);
            let mut after = None;
            while !is_over.load(Ordering::Acquire) {
                let wait = DeskWait {
                    desk: Some(key(0)),
                    after,
                    started: None,
                    stored: None,
                    seconds: Some(0.2),
                };
                let list = AskList {
                    desk: Some(key(0)),
                    ..AskList::default()
                };
                runtime.block_on(async {
                    if let Ok(now) = instance.call(&wait).await {
                        assert!(after.is_none_or(|before| before <= now.change));
                        after = Some(now.change);
                    }
                    if let Ok(listed) = instance.call(&list).await {
                        assert!(listed.asks.len() >= 200);
                    }
                });
            }
        });
        // Each time a few more writes are done, however slow the machine is.
        let mut before = 0;
        while started.elapsed() < Duration::from_secs(lasts) || kills < 3 {
            let pause = Duration::from_millis(50 + kills * 137 % 900);
            home.until("more is written", || {
                taken.load(Ordering::Acquire) > before + 5
            });
            std::thread::sleep(pause);
            assert_eq!(http(home, "GET /yard-0", b"").status, 200);
            drop(server);
            before = taken.load(Ordering::Acquire);
            kills += 1;
            server = home.serve_on("yard-0");
        }
        drop(ends);
        let kept = commands.into_iter().flat_map(|it| it.join().unwrap());
        let kept = kept.collect();
        drop(server);
        kept
    });

    let _server = home.serve_on("yard-0");
    println!("{} asks acknowledged over {kills} kills", kept.len());
    let instance = instance(&home);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        for at in 0..2 {
            let desk = key(at);
            let list = AskList {
                desk: Some(desk.clone()),
                ..AskList::default()
            };
            let listed = instance.call(&list).await.unwrap().asks;
            let ids: BTreeSet<&str> = listed.iter().map(|ask| &*ask.id).collect();
            assert_eq!(ids.len(), listed.len(), "a number is repeated");
            let theirs = kept.iter().filter(|(on, ..)| *on == desk);
            assert!(theirs.clone().count() > 0);
            let said: BTreeSet<&str> = theirs.clone().map(|(_, id, ..)| &**id).collect();
            assert_eq!(
                said.len(),
                theirs.clone().count(),
                "a number was said twice"
            );
            for (_, id, title, is_answered) in theirs {
                let show = AskShow {
                    desk: Some(desk.clone()),
                    id: id.clone(),
                };
                let now = instance.call(&show).await.unwrap().now;
                assert_eq!(now.posted.title, *title);
                let comment = now.answer.map(|answer| answer.comment);
                assert!(!is_answered || comment.as_ref() == Some(title), "{id}");
            }
        }
    });
}

/// A file that may grow no further stands for a full disk: the server meets
/// both as a write that fails.
#[test]
fn a_full_disk_refuses_a_write_says_so_and_keeps_what_was_there() {
    let home = Home::new("");
    let server = home.serve();
    home.desk(&["ask", "--bead", "lamps-1", "--title", "Before"]);
    drop(server);
    let mut command = std::process::Command::new("/bin/sh");
    let desk = home.command(&[]);
    let program = desk.get_program().to_str().unwrap();
    // In blocks of 512 bytes: room for the database, not for much more.
    let script = format!("trap '' XFSZ; ulimit -f 400; exec '{program}' serve");
    command.args(["-c", &script]);
    command.current_dir(home.dir.path()).env_clear();
    command.envs(desk.get_envs().filter_map(|(name, set)| Some((name, set?))));
    let _ = std::fs::remove_file(home.config().join("data/listen"));
    let server = home.answering(command, &["list"]);

    let question = WORDS.repeat(100);
    let post = |title: &str| {
        let words = ["ask", "--bead", "lamps-1", "--title", title, "--question"];
        home.run(&[&words[..], &[&question]].concat())
    };
    let mut kept = 1;
    let started = Instant::now();
    let refused = loop {
        assert!(started.elapsed() < PATIENCE, "it never filled");
        match post(&format!("During {kept}")) {
            (_, _, 0) => kept += 1,
            refused => break refused,
        }
    };
    assert_eq!(refused.2, 1);
    assert!(refused.1.contains("The desk's records:"), "{}", refused.1);
    println!("after {kept} asks: {}", refused.1);
    let listed = || home.desk(&["list"]);
    let before = listed();
    assert_eq!(before.lines().count(), kept);
    assert!((1..kept).all(|n| before.contains(&format!("During {n}"))));
    // Longer than what there was no room for: an ask holds more than its question.
    let comment = question.repeat(2);
    assert_eq!(home.run(&["answer", "Q1", "--comment", &comment]).2, 1);
    assert!(home.desk(&["show", "Q1"]).contains("Before"));
    drop(server);

    let _server = home.serve();
    assert_eq!(listed(), before);
    assert_eq!(post("After").2, 0);
    assert_eq!(listed().lines().count(), kept + 1);
}
