use super::made::{BROKEN, HELD, INBOX, Made};
use super::*;
use ahjo_app_kit::link::server::runtime;
use std::time::{Duration, Instant};

const TIDES: &str = "---\nkind: note\n---\n# Tides\n\nThey pull the [[kelp]], not the [[sand]].\n";

fn made() -> Made {
    Made::of(&[
        ("sea/tides.md", TIDES),
        ("sea/kelp.md", "# Kelp\n\nIt grows fast.\n"),
        ("notes/_inbox/rope.md", "# Rope\n\nFrayed.\n"),
    ])
}

fn now<T>(work: impl Future<Output = T>) -> T {
    runtime().block_on(work)
}

/// What `ask` gives, once it gives something: a brain's home follows its
/// files a moment later.
fn soon<T>(what: &str, mut ask: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(20));
    loop {
        if let Some(got) = ask() {
            return got;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Every page, once its home has read them all.
fn all(brain: &Brain) -> Pages {
    soon("all the pages", || {
        let (pages, news) = now(brain.refresh(None)).unwrap();
        news.partial.is_none().then(|| pages.expect("its pages"))
    })
}

/// The pages after `known`, asked for as the app does, once `is_there`.
fn followed(brain: &Brain, known: Arc<Pages>, is_there: impl Fn(&[&str]) -> bool) -> Arc<Pages> {
    let mut known = known;
    soon("what changed", || {
        let (next, news) = now(brain.refresh(Some(known.clone()))).unwrap();
        if let Some(next) = next {
            known = Arc::new(next);
        }
        (news.partial.is_none() && is_there(&paths(&known))).then(|| known.clone())
    })
}

fn paths(pages: &Pages) -> Vec<&str> {
    pages.all.iter().map(|it| it.page.path.as_str()).collect()
}

/// What the app does with a brain, the same wherever it is served.
fn works(made: &Made, brain: &Brain) {
    let pages = all(brain);
    let before = ["notes/_inbox/rope.md", "sea/kelp.md", "sea/tides.md"];
    assert_eq!(paths(&pages), before);
    assert_eq!(pages.inbox.as_deref(), Some(INBOX));
    let waiting: Vec<bool> = pages.all.iter().map(|it| it.is_inbox).collect();
    assert_eq!(waiting, [true, false, false]);

    let tides = now(brain.show("sea/tides.md")).unwrap();
    assert_eq!(tides.text, TIDES);
    assert_eq!(tides.body().trim_start().lines().next(), Some("# Tides"));
    assert_eq!(tides.linked("kelp"), Some("sea/kelp.md"));
    assert_eq!(tides.linked("sand"), None);
    assert_eq!(
        std::fs::read_to_string(&tides.file).unwrap(),
        TIDES,
        "its file is named where the brain is"
    );
    let gone = now(brain.show("sea/foam.md")).unwrap_err();
    assert!(is_gone(&gone), "{gone:?}");

    let hits = now(brain.search("grows")).unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].path, "sea/kelp.md");
    assert!(hits[0].snippet.contains("»grows«"), "{hits:?}");

    // Written over what was read, and then over what was written.
    let write = |text: &str, over: Over| now(brain.write("sea/tides.md", text, "Edit", over));
    let one = write("# Tides\n\nOne.\n", Over::Version(tides.version.clone())).unwrap();
    assert_eq!(one.path, "sea/tides.md");
    assert!(one.commit.is_some());
    write("# Tides\n\nTwo.\n", Over::Version(one.version)).unwrap();
    assert_eq!(made.committed("sea/tides.md"), "# Tides\n\nTwo.\n");

    // Over what it no longer is, or as a new page in its place: it stays.
    let stale = write("# Tides\n\nThree.\n", Over::Version(tides.version));
    assert_eq!(stale, Err(NotWritten::Changed));
    let taken = write("# Tides\n\nThree.\n", Over::Nothing);
    assert_eq!(taken, Err(NotWritten::Changed));
    assert_eq!(made.committed("sea/tides.md"), "# Tides\n\nTwo.\n");

    let foam = now(brain.write("sea/foam.md", "# Foam\n", "Add", Over::Nothing)).unwrap();
    assert_eq!(foam.path, "sea/foam.md");
    assert_eq!(made.committed("sea/foam.md"), "# Foam\n");

    // Over what was taken out meanwhile: it is not there again.
    made.take("sea/foam.md");
    let over = Over::Version(foam.version);
    let lost = now(brain.write("sea/foam.md", "# Foam\n\nMore.\n", "Edit", over));
    assert_eq!(lost, Err(NotWritten::Changed));
    assert!(!made.pages().join("sea/foam.md").exists());
    made.put("sea/foam.md", "# Foam\n");

    let days = now(brain.days("UTC")).unwrap().days;
    assert!(
        (days.iter().flat_map(|day| &day.pages)).any(|page| page == "sea/foam.md"),
        "{days:?}"
    );
    made.git(&["mv", "notes/_inbox/rope.md", "sea/rope.md"]);
    made.git(&["commit", "-qm", "File the rope"]);
    let filed = now(brain.filed()).unwrap().filed;
    assert_eq!(filed.len(), 1, "{filed:?}");
}

#[test]
fn a_brain_works_on_its_own_server() {
    let made = made();
    let server = made.serve();
    works(&made, &made.at(&[&server.url]));
}

#[test]
fn a_brain_works_through_swarms_node() {
    let made = made();
    let node = made.serve_as_before();
    works(&made, &made.at(&[&node.url]));
}

/// The node says it with a conflict's status and with a proxy's.
#[test]
fn a_nodes_refusal_is_told_in_its_own_words() {
    let made = made();
    let node = made.serve_as_before();
    let brain = made.at(&[&node.url]);
    let tides = now(brain.show("sea/tides.md")).unwrap();
    for why in [HELD, BROKEN] {
        for (path, over) in [
            ("sea/tides.md", Over::Version(tides.version.clone())),
            ("sea/foam.md", Over::Nothing),
        ] {
            match now(brain.write(path, &format!("# Foam\n\n{why}\n"), "Edit", over)) {
                Err(NotWritten::Refused(told)) => {
                    assert!(told.message.contains(why) && !is_away(&told), "{told:?}");
                }
                other => panic!("{path}: {other:?}"),
            }
        }
    }
}

#[test]
fn what_was_read_of_one_brain_is_not_shown_as_anothers() {
    let (made, other) = (made(), made());
    let (first, second) = (made.serve(), other.serve());
    let before = Arc::new(all(&made.at(&[&first.url])));
    now(made.at(&[&first.url]).show("sea/tides.md")).unwrap();
    let brain = made.at(&[&second.url]);
    let kept = || kept::page(brain.folder().unwrap(), "sea/tides.md");
    assert!(kept().is_some());
    now(brain.refresh(Some(before))).unwrap();
    assert!(kept().is_none());
}

#[test]
fn a_brain_that_answers_is_not_kept_waiting_by_a_place_after_it() {
    let made = made();
    let server = made.serve();
    // It takes a connection and never answers.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let place = format!("http://{}", silent.local_addr().unwrap());
    let brain = made.at(&[&server.url, &place]);
    let begun = Instant::now();
    now(brain.refresh(None)).unwrap();
    // The silent one is given up after 5 s.
    assert!(begun.elapsed() < Duration::from_secs(5));
}

/// Only what changed is asked for, and what another took out goes, also
/// what was kept of it.
fn follows(made: &Made, brain: &Brain) {
    let first = Arc::new(all(brain));
    let (same, _) = now(brain.refresh(Some(first.clone()))).unwrap();
    assert!(same.is_none(), "nothing changed");

    now(brain.show("sea/kelp.md")).unwrap();
    made.put("sea/foam.md", "# Foam\n\nWhite.\n");
    made.take("sea/kelp.md");
    let after = ["notes/_inbox/rope.md", "sea/foam.md", "sea/tides.md"];
    followed(brain, first, |paths| paths == after);
    assert!(kept::page(brain.folder().unwrap(), "sea/kelp.md").is_none());
}

#[test]
fn a_server_is_asked_only_for_what_changed() {
    let made = made();
    let server = made.serve();
    follows(&made, &made.at(&[&server.url]));
}

#[test]
fn a_brain_without_pages_may_get_another_inbox() {
    let made = Made::of(&[]);
    let server = made.serve();
    let brain = made.at(&[&server.url]);
    let first = Arc::new(all(&brain));
    assert_eq!(first.inbox.as_deref(), Some(INBOX));
    made.put("brain.toml", "inbox = \"notes/new\"\n");
    let next = soon("the other inbox", || {
        now(brain.refresh(Some(first.clone()))).unwrap().0
    });
    assert_eq!(next.inbox.as_deref(), Some("notes/new"));
}

#[test]
fn a_node_is_asked_only_for_what_changed() {
    let made = made();
    let node = made.serve_as_before();
    follows(&made, &made.at(&[&node.url]));
}

#[test]
fn a_page_read_before_reads_on_while_the_brain_is_away() {
    let made = made();
    let server = made.serve();
    let brain = made.at(&[&server.url]);
    all(&brain);
    assert!(!now(brain.read("sea/tides.md")).unwrap().is_kept);
    drop(server);

    let tides = now(brain.read("sea/tides.md")).unwrap();
    assert!(tides.is_kept);
    assert_eq!(tides.shown.text, TIDES);
    assert_eq!(tides.shown.linked("kelp"), Some("sea/kelp.md"));
    let kelp = now(brain.read("sea/kelp.md")).unwrap_err();
    assert!(is_away(&kelp), "{kelp:?}");
    let written = now(brain.write("sea/tides.md", "# Tides\n", "Edit", Over::Nothing));
    assert!(matches!(written, Err(NotWritten::Refused(why)) if is_away(&why)));

    let _server = made.serve();
    assert!(!now(brain.read("sea/tides.md")).unwrap().is_kept);
}

#[test]
fn the_next_start_has_what_the_last_one_read() {
    let made = made();
    let server = made.serve();
    let brain = made.at(&[&server.url]);
    assert!(brain.kept().is_none());
    // What the app kept when it read the brain's files itself.
    let folder = brain.folder().unwrap();
    std::fs::create_dir_all(folder.join("pages/sea")).unwrap();
    std::fs::write(folder.join("pages/sea/tides.md"), TIDES).unwrap();
    std::fs::write(folder.join("brain.json"), "{}").unwrap();
    brain.keep(&all(&brain), &Placement::default()).unwrap();
    let kept = std::fs::read_dir(folder).unwrap();
    let kept: Vec<_> = kept.map(|it| it.unwrap().file_name()).collect();
    assert_eq!(kept, ["read.json"]);

    let next = made.at(&[&server.url]);
    let (pages, _) = next.kept().expect("what was kept");
    assert_eq!(pages.all.len(), 3);
    assert_eq!(pages.inbox.as_deref(), Some(INBOX));
    let (changed, _) = now(next.refresh(Some(Arc::new(pages)))).unwrap();
    assert!(changed.is_none(), "nothing was read again");
}

/// A brain moved from the node to a server of its own is read there from
/// then on: while that server is away, the node's is the brain as it was
/// before the move.
#[test]
fn a_brain_that_moved_is_not_read_where_it_was() {
    let (made, old) = (made(), made());
    let node = old.serve_as_before();
    let server = made.serve();
    let (at, node_at) = (server.url.clone(), node.url.clone());
    drop(server);
    let brain = made.at(&[&at, &node_at]);
    let before = Arc::new(all(&brain));
    assert_eq!(brain.served(), node_at);

    let server = made.serve();
    made.put("sea/foam.md", "# Foam\n");
    let moved = followed(&brain, before, |paths| paths.contains(&"sea/foam.md"));
    assert_eq!(brain.served(), at);
    assert_eq!(moved.all.len(), 4);

    drop(server);
    let away = now(brain.refresh(Some(moved))).unwrap_err();
    assert!(is_away(&away), "{away:?}");
    assert_eq!(brain.served(), at);
    // Nor by the next start, which has where it was from what is kept.
    brain
        .keep(&Pages::default(), &Placement::default())
        .unwrap();
    let next = made.at(&[&at, &node_at]);
    next.kept().unwrap();
    assert!(is_away(&now(next.refresh(None)).unwrap_err()));
}

#[test]
fn a_failed_push_is_told_where_it_can_be() {
    let made = made();
    let server = made.serve();
    let brain = made.at(&[&server.url]);
    let pushes = |brain: &Brain| now(brain.refresh(None)).unwrap().1.pushes;
    assert_eq!(pushes(&brain), Pushes::Fine);
    let lock = made.pages().join(".git/objects/maintenance.lock");
    let ago = std::time::SystemTime::now() - std::time::Duration::from_secs(13 * 60 * 60);
    let left = std::fs::File::create(&lock).unwrap();
    left.set_modified(ago).unwrap();
    drop(left);
    let told = soon("the maintenance lock", || match pushes(&brain) {
        Pushes::Unpacked(told) => Some(told),
        _ => None,
    });
    assert!(told.contains("maintenance.lock"), "{told}");
    std::fs::remove_file(&lock).unwrap();
    // A remote with no branch of it to push to.
    let nowhere = made.dir.join("nowhere");
    made.git(&["remote", "add", "origin", nowhere.to_str().unwrap()]);
    now(brain.write("sea/foam.md", "# Foam\n", "Add", Over::Nothing)).unwrap();
    let told = soon("the failed push", || match pushes(&brain) {
        Pushes::Failed(told) => Some(told),
        _ => None,
    });
    assert!(told.contains("push"), "{told}");

    let node = made.serve_as_before();
    assert_eq!(pushes(&made.at(&[&node.url])), Pushes::Untold);
}

#[test]
fn a_named_address_comes_before_the_brain_beside_it() {
    let places = |from: Option<&str>| {
        let from = from.map(|url| Remote {
            name: "lantern".into(),
            url: url.into(),
        });
        Brain::new(from, "http://lantern:7300/", None).places
    };
    assert_eq!(
        places(Some("http://lantern:7400")),
        ["http://lantern:7400", "http://lantern:7330"]
    );
    assert_eq!(
        places(None),
        [
            "http://127.0.0.1:7330",
            "http://lantern:7330",
            "http://lantern:7300"
        ]
    );
}

#[test]
fn a_refusal_says_what_the_check_found() {
    let said = "brain: brain check refuses this commit; fix and commit again (nothing was \
                committed):\nbroken link [[nope]] in a.md";
    assert_eq!(
        before::plain(said),
        "The brain's check found: broken link [[nope]] in a.md"
    );
    assert_eq!(
        before::plain(" x has an uncommitted change "),
        "x has an uncommitted change"
    );
}

/// Only a server that does not know of spans is asked for UTC's days: any
/// other refusal is told, so that bars and list are of the same days.
#[test]
fn days_are_utcs_only_where_spans_are_not_known() {
    use axum::{Json, Router, http::StatusCode, routing::post};
    use serde_json::{Value, json};
    let days = |code: &'static str, message: &'static str| {
        let answer = move |Json(asked): Json<Value>| async move {
            match asked.get("span") {
                Some(span) if !span.is_null() => (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error": {"code": code, "message": message}})),
                ),
                _ => (
                    StatusCode::OK,
                    Json(
                        json!({"days": [{"day": "2031-02-03", "pages": ["a.md"]}], "reordered": 0}),
                    ),
                ),
            }
        };
        now(async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let app = Router::new().route("/api/call/day_list", post(answer));
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            let said = ahjo_app_kit::release::Greeting {
                product: "brain".into(),
                instance: "test".into(),
                version: "0.1.0".into(),
                serves: "0.1.0".into(),
            };
            ahjo::At(&url, &said).days("Asia/Tokyo").await
        })
    };
    let old = days(
        "invalid_argument",
        "unknown arguments: span; accepted fields: none",
    );
    assert_eq!(old.unwrap().days.len(), 1);
    for (code, message) in [
        ("invalid_argument", "Asia/Tokyo is no time zone"),
        ("git_failed", "the history is broken"),
    ] {
        assert_eq!(days(code, message).unwrap_err().message, message);
    }
}
