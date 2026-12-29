//! The desk in a browser: its page, and what the page asks of the server
//! that nothing else does.

mod home;

use std::time::{Duration, Instant};

use ahjo_desk_contract::{
    ATTACHED_PATH, AskAnswer, AskComment, AskList, AskRead, AskShow, AskSync, AsksSynced,
    AttachmentList, Copied, DeskWait, PAINTING_PATH, Verdict, WorkShow,
};
use home::{Home, Page, http};
use serde_json::json;

const LAMPS: &str = "[desk]\nuser = \"Robin <3\"\n\
    [desk.desks.lamps]\nname = \"Lamps & Oil\"\nprefix = \"L\"\nrepo = \"~\"\n";

fn get(home: &Home, path: &str) -> Page {
    http(home, &format!("GET {path}"), b"")
}

fn text(page: &Page) -> String {
    String::from_utf8(page.body.clone()).unwrap()
}

fn answer(attachments: Vec<Copied>) -> AskAnswer {
    AskAnswer {
        desk: None,
        id: "L1".into(),
        round: 1,
        stored: 0,
        revision: None,
        verdict: Verdict::Marks,
        options: Vec::new(),
        comment: String::new(),
        answers: Default::default(),
        attachments,
        marks: None,
        via: None,
        to_tell: false,
    }
}

const ASK: &[&str] = &["ask", "--bead", "lamps-1", "--title", "Which wood?"];

#[test]
fn a_desk_opens_as_a_page_of_its_own_and_only_for_its_own_site() {
    let home = Home::new(LAMPS);
    let _server = home.serve();
    let only = get(&home, "/");
    assert_eq!(only.status, 302);
    assert!(only.head.contains("location: /lamps"), "{}", only.head);
    let page = get(&home, "/lamps");
    assert_eq!(page.status, 200);
    for safe in ["frame-ancestors 'none'", "default-src 'self'"] {
        assert!(page.head.contains(safe), "{}", page.head);
    }
    let words = text(&page);
    for said in ["Lamps &amp; Oil", "Robin &lt;3", "data-desk=\"lamps\""] {
        assert!(words.contains(said), "{said}: {words}");
    }
    assert!(!words.contains("{{"), "{words}");
    // Every file it names is there, and may be kept.
    let named: Vec<&str> = (words.split('"'))
        .filter(|it| it.starts_with("/page/"))
        .collect();
    assert!(named.len() >= 3, "{named:?}");
    for file in named {
        let file = get(&home, file);
        assert_eq!(file.status, 200);
        assert!(file.head.contains("immutable"), "{}", file.head);
    }
    assert!(get(&home, "/page/old/app.js").head.contains("no-cache"));
    assert_eq!(get(&home, "/boats").status, 404);

    let foreign = "Origin: https://elsewhere.example";
    let asked = "Content-Type: application/json\nContent-Length: 2";
    for request in [
        format!("GET /lamps\n{foreign}"),
        format!("POST /api/call/ask_list\n{foreign}\n{asked}"),
        format!("POST {ATTACHED_PATH}?name=a\n{foreign}\n{asked}"),
    ] {
        assert_eq!(http(&home, &request, b"{}").status, 403, "{request}");
    }
}

#[test]
fn several_desks_are_named_but_for_one_that_is_unlisted() {
    let home = Home::new(&format!(
        "{LAMPS}[desk.desks.boats]\nprefix = \"B\"\n\
         [desk.desks.den]\nprefix = \"D\"\nunlisted = true\n"
    ));
    let _server = home.serve_on("lamps");
    let page = text(&get(&home, "/"));
    for link in ["href=\"/lamps\">Lamps &amp; Oil<", "href=\"/boats\">boats<"] {
        assert!(page.contains(link), "{page}");
    }
    assert!(!page.contains("den"), "{page}");
    assert_eq!(get(&home, "/den").status, 200);
}

#[test]
fn an_asks_number_alone_opens_it_on_its_desk() {
    let home = Home::new(&format!(
        "{LAMPS}[desk.desks.boats]\nprefix = \"LB\"\n\
         [desk.desks.den]\nprefix = \"D\"\nunlisted = true\n"
    ));
    let _server = home.serve_on("lamps");
    for (id, at) in [("L1", "/lamps#L1"), ("LB12", "/boats#LB12")] {
        let page = get(&home, &format!("/ask/{id}"));
        assert_eq!(page.status, 302, "{id}");
        let at = format!("location: {at}\r\n");
        assert!(page.head.contains(&at), "{}", page.head);
    }
    for id in ["X1", "L", "1", "l1", "L1x", "D1"] {
        assert_eq!(get(&home, &format!("/ask/{id}")).status, 404, "{id}");
    }
}

#[test]
fn a_theme_is_the_files_of_its_folder_and_no_others() {
    let home = Home::new(&format!("{LAMPS}theme = \"~/look\"\n"));
    home.file("look/style.css", "body{color:red}");
    home.file("look/emblem.svg", "<svg/>");
    home.file("look/fonts/a.woff2", "font");
    home.file("look/notes.txt", "mine");
    home.file("secret.css", "secret");
    #[cfg(unix)]
    std::os::unix::fs::symlink("../secret.css", home.dir.path().join("look/link.css")).unwrap();
    let _server = home.serve();
    let page = text(&get(&home, "/lamps"));
    let own = page.find("/style.css").unwrap();
    let theme = page.find("/page/theme/lamps/style.css").unwrap();
    assert!(own < theme, "the theme is read last: {page}");
    assert!(page.contains("/page/theme/lamps/emblem.svg"), "{page}");
    for (file, kind) in [("style.css", "text/css"), ("fonts/a.woff2", "font/woff2")] {
        let file = get(&home, &format!("/page/theme/lamps/{file}"));
        assert_eq!(file.status, 200);
        assert!(file.head.contains(kind), "{}", file.head);
    }
    for other in [
        "notes.txt",
        "link.css",
        "..%2fsecret.css",
        "../secret.css",
        "fonts",
        "none.css",
    ] {
        let page = get(&home, &format!("/page/theme/lamps/{other}"));
        assert_eq!(page.status, 404, "{other}: {}", text(&page));
    }
}

#[test]
fn a_page_left_open_hears_of_a_change_at_once_and_knows_which_list_is_newer() {
    let home = Home::new(LAMPS);
    let _server = home.serve();
    let wait = |after, seconds| {
        let desk = None;
        let asked = DeskWait {
            desk,
            after,
            started: None,
            stored: None,
            seconds,
        };
        home.call(&asked).unwrap()
    };
    let list = || home.call(&AskList::default()).unwrap();
    let first = wait(None, None);
    assert_eq!((first.change, list().change), (0, 0));
    let page = text(&get(&home, "/lamps"));
    assert!(page.contains(&format!("data-build=\"{}\"", first.page)));
    assert_eq!(wait(Some(0), Some(0.05)), first);

    home.desk(&[ASK, &["--option", "Oak", "--option", "Ash"]].concat());
    home.file("p/oak.png", "picture");
    home.file("p/a.html", "a page");
    let more = ["--media", "p/a.html", "--media", "p/oak.png"];
    home.desk(&[ASK, &more].concat());
    let seen = wait(Some(0), None).change;
    assert_eq!(seen, 2);
    let rows = list();
    assert_eq!(rows.change, seen);
    assert_eq!((rows.asks[0].options, &rows.asks[0].picture), (2, &None));
    assert_eq!(rows.asks[1].picture.as_deref(), Some("m2"));

    std::thread::scope(|threads| {
        let heard = threads.spawn(|| (wait(Some(seen), None), Instant::now()));
        std::thread::sleep(Duration::from_millis(200));
        home.call(&AskComment {
            desk: None,
            id: "L1".into(),
            round: None,
            text: "Oak is dear".into(),
            author: None,
            session: None,
        })
        .unwrap();
        let said = Instant::now();
        let (heard, at) = heard.join().unwrap();
        assert_eq!(heard.change, seen + 1);
        assert!(at.saturating_duration_since(said) < Duration::from_secs(2));
    });
    // A desk put back from a copy has fewer changes than the page saw.
    assert_eq!(wait(Some(99), None).change, seen + 1);
}

#[test]
fn files_go_with_an_answer_and_the_agent_finds_them_under_their_names() {
    let home = Home::new(LAMPS);
    let _server = home.serve();
    home.desk(ASK);
    let send = |name: &str, body: &[u8]| -> Copied {
        let length = body.len();
        let request = format!("POST {ATTACHED_PATH}?name={name}\nContent-Length: {length}");
        let page = http(&home, &request, body);
        assert_eq!(page.status, 200, "{}", text(&page));
        serde_json::from_slice(&page.body).unwrap()
    };
    let plan = send("my%20plan.html", b"<script>alert(1)</script>");
    let photo = send("photo.png", b"a photo");
    assert_eq!((&*plan.name, plan.size), ("my plan.html", 25));
    let refused = |files: Vec<Copied>| home.call(&answer(files)).unwrap_err().code;
    let named = |name: &str| Copied {
        name: name.into(),
        ..photo.clone()
    };
    for name in [
        "../a", "a/b", "", "..", "a\nb", "C:a", "a.", "a ", "con.txt", "LPT1",
    ] {
        assert_eq!(refused(vec![named(name)]), "bad_ask", "{name:?}");
    }
    assert_eq!(refused(vec![photo.clone(); 21]), "bad_ask");
    let never = Copied {
        hash: "0".repeat(64),
        ..photo.clone()
    };
    assert_eq!(refused(vec![never]), "no_copy");
    assert_eq!(refused(Vec::new()), "bad_ask");

    let answered = home.call(&answer(vec![plan.clone(), photo.clone()]));
    assert_eq!(answered.unwrap().line().says, "2 files");
    let at = |file: &Copied| format!("{ATTACHED_PATH}/lamps/L1/1/{}", file.hash);
    let page = get(&home, &at(&plan));
    assert!(page.head.contains("content-disposition: attachment"));
    assert!(!page.head.contains("text/html"), "{}", page.head);
    let page = get(&home, &at(&photo));
    assert_eq!(page.body, b"a photo");
    assert!(page.head.contains("image/png") && page.head.contains("sandbox"));

    let asked = AttachmentList {
        desk: None,
        id: "L1".into(),
        round: None,
    };
    let files = home.call(&asked).unwrap().files;
    for (file, content) in files
        .iter()
        .zip([&b"<script>alert(1)</script>"[..], b"a photo"])
    {
        assert_eq!(std::fs::read(&file.path).unwrap(), content);
        assert!(file.path.ends_with(&file.name), "{file:?}");
    }
    // One that was changed where it was laid out is what came once more.
    std::fs::write(&files[1].path, "A PHOTO").unwrap();
    let again = home.call(&asked).unwrap().files;
    assert_eq!(std::fs::read(&again[1].path).unwrap(), b"a photo");
    let shown = home.desk(&["show", "L1"]);
    let here = format!("File my plan.html: {}\n", files[0].path);
    assert!(shown.contains("\nAttached: my plan.html\n"), "{shown}");
    assert!(shown.contains(&here), "{shown}");
    let elsewhere = home.device().desk(&["show", "L1"]);
    let there = format!("File my plan.html: {}\n", files[0].url);
    assert!(elsewhere.contains(&there), "{elsewhere}");
}

#[test]
fn an_ask_reads_in_words_and_a_file_too_large_is_refused() {
    let home = Home::new(LAMPS);
    let _server = home.serve();
    home.desk(ASK);
    let read = |round| {
        let id = "L1".into();
        let asked = AskRead {
            desk: None,
            id,
            round,
        };
        home.call(&asked)
    };
    assert_eq!(
        read(None).unwrap().text,
        home.desk(&["show", "L1"]).trim_end()
    );
    assert_eq!(read(Some(4)).unwrap_err().code, "unknown_ask");
    let big = vec![0; 25_000_001];
    let request = format!(
        "POST {ATTACHED_PATH}?name=a.bin\nContent-Length: {}",
        big.len()
    );
    let page = http(&home, &request, &big);
    assert_eq!(page.status, 400, "{}", text(&page));
    let show = AskShow {
        desk: None,
        id: "L1".into(),
    };
    assert_eq!(home.call(&show).unwrap().now.answer, None);
}

#[cfg(unix)]
#[test]
fn the_work_is_read_when_asked_for_and_kept_for_who_asks_again() {
    let home = Home::new(&format!("{LAMPS}slice = \"lamps-1\"\n"));
    home.beads(&[]);
    let issues = json!([
        {"id": "lamps-1", "title": "Shades", "status": "open", "issue_type": "epic"},
        {"id": "lamps-1.1", "title": "Linen", "status": "in_progress", "assignee": "Elm"},
        {"id": "lamps-1.2", "title": "Silk", "status": "open"},
    ]);
    home.file("bd-list", issues.to_string());
    let _server = home.serve();
    let work = |fresh| home.call(&WorkShow { desk: None, fresh });
    let reads = || std::fs::read_to_string(home.dir.path().join("bd-reads")).unwrap();
    let first = work(false).unwrap();
    let slice = first.slice.clone().unwrap();
    assert_eq!(
        (&*slice.title, slice.working, slice.waiting),
        ("Shades", 1, 1)
    );
    assert_eq!(first.working[0].assignee, "Elm");
    home.file("bd-list", "[]");
    assert_eq!(work(false).unwrap(), first);
    assert_eq!(reads().lines().count(), 1);
    assert!(work(true).unwrap().working.is_empty());
    home.file("bd-fails", "the store is locked");
    let error = work(true).unwrap_err();
    assert!(error.message.contains("the store is locked"), "{error:?}");
}

#[test]
fn an_app_reads_whole_what_changed_since_it_last_read() {
    let home = Home::new(LAMPS);
    let server = home.serve();
    home.desk(ASK);
    home.desk(&["ask", "--bead", "lamps-2", "--title", "Which oil?"]);
    let read = |last: Option<&AsksSynced>| {
        let asked = AskSync {
            desk: None,
            after: last.map(|last| last.change),
            started: last.map(|last| last.started.clone()),
        };
        let read = home.call(&asked).unwrap();
        let ids: Vec<String> = read.asks.iter().map(|ask| ask.id.clone()).collect();
        (ids, read)
    };
    let (ids, first) = read(None);
    assert_eq!(ids, ["L1", "L2"]);
    assert_eq!(read(Some(&first)).0, [""; 0]);
    home.call(&answer_in_words("Oak")).unwrap();
    home.desk(&[
        "ask",
        "--round",
        "L1",
        "--bead",
        "lamps-1",
        "--title",
        "Oak, then?",
    ]);
    let (ids, then) = read(Some(&first));
    assert_eq!(ids, ["L1"]);
    let rounds = &then.asks[0];
    assert_eq!((rounds.now.round, rounds.history.len()), (2, 1));
    let said = rounds.history[0].answer.as_ref().unwrap();
    assert_eq!(said.comment, "Oak");
    // Started again, as after a restore, which counts its changes anew: all.
    drop(server);
    let _server = home.serve();
    let waited = DeskWait {
        after: Some(then.change),
        started: Some(then.started.clone()),
        ..DeskWait::default()
    };
    let now = home.call(&waited).unwrap();
    assert!(now.started != then.started && now.change == then.change);
    let (ids, all) = read(Some(&then));
    assert_eq!(ids, ["L1", "L2"]);
    assert_eq!(all.change, then.change);
}

fn answer_in_words(words: &str) -> AskAnswer {
    AskAnswer {
        verdict: Verdict::Marks,
        comment: words.into(),
        ..answer(Vec::new())
    }
}

#[test]
fn a_file_is_shown_before_its_answer_goes_and_a_world_by_its_paintings() {
    let home = Home::new(&format!(
        "{LAMPS}work = \"~/work\"\n[desk.desks.lamps.world]\nground = \"#0e1712\"\n\
         raised = \"#15211a\"\nline = \"#25362a\"\nink = \"#ede6d4\"\ndim = \"#9eaa92\"\n\
         painting = \"wall.png\"\n\
         paintings = {{ stage = \"stage.png\", loop = \"stage.mp4\" }}\n"
    ));
    let wall = image::RgbaImage::from_pixel(2400, 1000, image::Rgba([20, 90, 40, 255]));
    home.file("work/readme", "");
    home.file("work/stage.mp4", "a clip");
    home.file("secret.png", "not for the desk");
    let work = home.dir.path().join("work");
    #[cfg(unix)]
    std::os::unix::fs::symlink("../secret.png", work.join("stage.png")).unwrap();
    wall.save(work.join("wall.png")).unwrap();
    let _server = home.serve();

    let request = format!("POST {ATTACHED_PATH}?name=photo.png\nContent-Length: 7");
    let photo: Copied = serde_json::from_slice(&http(&home, &request, b"a photo").body).unwrap();
    let at = |hash: &str| get(&home, &format!("{ATTACHED_PATH}/{hash}?name=photo.png"));
    let page = at(&photo.hash);
    assert!(page.head.contains("image/png") && page.head.contains("sandbox"));
    assert_eq!(page.body, b"a photo");
    assert_eq!(at(&"0".repeat(64)).status, 404);
    assert_eq!(at("..%2F..%2Fmain.toml").status, 404);

    let painting = |place: &str| get(&home, &format!("{PAINTING_PATH}/lamps/{place}"));
    let small = painting("tile");
    assert!(small.head.contains("image/jpeg"), "{}", small.head);
    let small = image::load_from_memory(&small.body).unwrap();
    assert_eq!((small.width(), small.height()), (1200, 500));
    // One painted over is shown as it is now.
    image::imageops::crop_imm(&wall, 0, 0, 600, 600)
        .to_image()
        .save(work.join("wall.png"))
        .unwrap();
    let anew = image::load_from_memory(&painting("tile").body).unwrap();
    assert_eq!((anew.width(), anew.height()), (600, 600));
    // Its stage as it moves is the clip itself, and no still stands for one.
    let clip = painting("loop");
    assert!(clip.head.contains("video/mp4"), "{}", clip.head);
    assert_eq!(clip.body, b"a clip");
    for place in ["stage", "loop-narrow", "cellar", ".."] {
        assert_eq!(painting(place).status, 404, "{place}");
    }
}
