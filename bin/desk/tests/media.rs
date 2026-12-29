//! What an ask showed stays what it was: the desk keeps its own copies,
//! whatever becomes of the files, the folder they are kept in, or the way
//! they came.

mod home;

use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Command;
use std::time::{Duration, Instant};

use ahjo_desk_contract::{
    ATTACHED_PATH, Ask, AskAnswer, AskCreate, Copied, MEDIA_PATH, SHOWN_PATH,
};
use home::{Home, PATIENCE, Page, Serving, http};
use serde_json::json;

const ASK: &[&str] = &["ask", "--bead", "oil-1", "--title", "T", "--media"];

fn post(home: &Home, media: &[&str]) -> String {
    home.desk(&[ASK, media].concat())
}

/// What the desk shows for a picture, after being led to it.
fn shown(home: &Home, of: &str) -> Page {
    let page = http(home, &format!("GET {SHOWN_PATH}/desk/{of}"), b"");
    match page.status {
        302 => {
            let to = page
                .head
                .lines()
                .find_map(|line| line.strip_prefix("location: "));
            http(home, &format!("GET {}", to.unwrap()), b"")
        }
        _ => page,
    }
}

fn ask(home: &Home, id: &str) -> Ask {
    serde_json::from_str(&home.desk(&["show", id, "--json"])).unwrap()
}

/// Every file under `folder`.
fn files(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let within = |entry: std::io::Result<std::fs::DirEntry>| {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path)
        } else {
            vec![path]
        }
    };
    entries.flat_map(within).collect()
}

fn near(home: &Home) -> Vec<PathBuf> {
    files(&home.config().join("data/media"))
}

#[test]
fn a_picture_stays_as_it_was_posted_and_is_kept_once() {
    let home = Home::new("");
    let server = home.serve();
    // Larger than a server takes in one piece unless told to.
    let oak: Vec<u8> = (0..5_000_000_u32).map(|at| (at % 251) as u8).collect();
    let path = home.file("oak.png", &oak);
    home.file("same.png", &oak);
    post(&home, &["oak.png", "same.png"]);
    assert_eq!(near(&home).len(), 1);
    home.file("oak.png", "pine");
    post(&home, &["oak.png"]);
    std::fs::remove_file(path).unwrap();
    for picture in ["Q1/1/m1", "Q1/1/m2"] {
        let page = shown(&home, picture);
        assert!(page.status == 200 && page.body == oak, "{}", page.head);
        assert!(
            page.head.contains("content-type: image/png"),
            "{}",
            page.head
        );
        assert!(page.head.contains("default-src 'none'"), "{}", page.head);
    }
    assert_eq!(shown(&home, "Q2/1/m1").body, b"pine");
    let part = format!("GET {SHOWN_PATH}/desk/Q1/1/m1/oak.png\nRange: bytes=2-4");
    let part = http(&home, &part, b"");
    assert_eq!((part.status, &*part.body), (206, &[2, 3, 4][..]));
    for none in [
        "Q1/1/m3",
        "Q1/2/m1",
        "Q9/1/m1",
        "Q1/1/m1/other.png",
        "Q1/1/m1/..%2Foak.png",
    ] {
        assert_eq!(shown(&home, none).status, 404, "{none}");
    }
    drop(server);
    let _server = home.serve();
    assert_eq!(shown(&home, "Q1/1/m1").body, oak);

    // One that was changed is never shown as what was posted, and posting
    // that again mends it.
    let hash = &ask(&home, "Q2").now.posted.media[0].files[0].hash;
    let copy = near(&home)
        .into_iter()
        .find(|copy| copy.ends_with(hash))
        .unwrap();
    std::fs::write(&copy, "bark!").unwrap();
    let page = shown(&home, "Q2/1/m1");
    let said = String::from_utf8(page.body).unwrap();
    assert!(
        page.status == 500 && said.contains("is not what was posted"),
        "{said}"
    );
    home.file("oak.png", "pine");
    post(&home, &["oak.png"]);
    assert_eq!(shown(&home, "Q2/1/m1").body, b"pine");
}

#[test]
fn a_page_keeps_what_is_beside_it() {
    let home = Home::new("");
    let _server = home.serve();
    let css = "@font-face { src: url('../fonts/My%20Oak.woff2') } p { background: url(oak.png) }";
    home.file("page/css/look.css", css);
    home.file("page/css/oak.png", "oak");
    home.file("page/fonts/My Oak.woff2", "letters");
    home.file("page/.secret", "no");
    home.file(
        "page/a/index.html",
        "<link rel=stylesheet href=../css/look.css>",
    );
    let page = home.file("page/index.html", "<link rel=stylesheet href=css/look.css>");
    post(&home, &["page/index.html"]);
    std::fs::remove_file(page).unwrap();
    let names = |id: &str| -> Vec<String> {
        let files = ask(&home, id).now.posted.media[0].files.clone();
        files.into_iter().map(|file| file.name).collect()
    };
    assert_eq!(
        names("Q1"),
        [
            "index.html",
            "a/index.html",
            "css/look.css",
            "css/oak.png",
            "fonts/My Oak.woff2"
        ]
    );
    let page = shown(&home, "Q1/1/m1");
    assert_eq!(page.body, b"<link rel=stylesheet href=css/look.css>");
    assert!(
        page.head
            .contains("sandbox allow-scripts; default-src 'self'"),
        "{}",
        page.head
    );
    // The address it was led to ends in its name, so this is beside it.
    let look = shown(&home, "Q1/1/m1/css/look.css").body;
    assert_eq!(
        String::from_utf8(look).unwrap(),
        "@font-face { src: url(data:font/woff2;base64,bGV0dGVycw==) } \
         p { background: url(oak.png) }"
    );
    let font = shown(&home, "Q1/1/m1/fonts/My%20Oak.woff2");
    assert_eq!(font.body, b"letters");

    // A root takes in what is above the page.
    let root = home.dir.path().join("page").display().to_string();
    let file = json!({"bead": "oil-1", "title": "T",
                      "media": [{"path": "page/a/index.html", "root": root}]});
    home.file("ask.json", file.to_string());
    home.desk(&["ask", "--file", "ask.json"]);
    assert_eq!(names("Q2")[0], "a/index.html");
    assert_eq!(shown(&home, "Q2/1/m1/css/oak.png").body, b"oak");

    for at in 0..2_000 {
        home.file(&format!("many/{at}.txt"), "x");
    }
    home.file("many/index.html", "x");
    let (_, said, code) = home.run(&[ASK, &["many/index.html"]].concat());
    assert!(code == 1 && said.contains("name one as \"root\""), "{said}");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("../ask.json", home.dir.path().join("page/out.json")).unwrap();
        let (_, said, code) = home.run(&[ASK, &["page/a/../index.html"]].concat());
        assert_eq!(code, 1, "{said}");
        home.file("page/index.html", "x");
        let (_, said, code) = home.run(&[ASK, &["page/index.html"]].concat());
        assert!(
            code == 1 && said.contains("leads out of the page's folder"),
            "{said}"
        );
    }
    assert_eq!(home.desk(&["list"]).lines().count(), 2);
}

#[test]
fn nothing_is_posted_until_every_file_has_come_whole() {
    let home = Home::new("");
    let _server = home.serve();
    let (_, said, code) = home.run(&[ASK, &["none.png"]].concat());
    assert!(code == 1 && said.contains("cannot read"), "{said}");
    // The SHA-256 of "oak".
    let oak = home.file("oak.png", "oak");
    let oak = ahjo_desk_server::hash(&mut std::fs::File::open(oak).unwrap(), &mut std::io::sink());
    let oak = oak.unwrap();
    let put = |hash: &str, length: usize, body: &[u8]| {
        let request = format!("PUT {MEDIA_PATH}/{hash}\nContent-Length: {length}");
        http(&home, &request, body).status
    };
    let asked = json!({"ask": {"bead": "oil-1", "title": "T", "media": [
        {"path": "/oak.png", "files": [{"name": "oak.png", "hash": oak, "size": 3}]}]}});
    let asked: AskCreate = serde_json::from_value(asked).unwrap();
    assert_ne!(put(&oak, 3, b"elm"), 201);
    assert_ne!(put("../../oak", 3, b"oak"), 201);
    assert_ne!(put(&"0".repeat(63), 3, b"oak"), 201);
    assert_eq!(home.call(&asked).unwrap_err().code, "no_copy");
    assert!(near(&home).is_empty(), "{:?}", near(&home));
    assert_eq!(home.desk(&["list"]), "\n");
    assert_eq!(put(&oak, 3, b"oak"), 201);
    home.call(&asked).unwrap();
    assert_eq!(shown(&home, "Q1/1/m1").body, b"oak");
    // Another site's page sends the desk nothing.
    let request = format!("PUT {MEDIA_PATH}/{oak}\nOrigin: https://example.com\nContent-Length: 3");
    assert_eq!(http(&home, &request, b"oak").status, 403);
    let bare = json!({"ask": {"bead": "oil-1", "title": "T", "media": [{"path": "/oak.png"}]}});
    let bare: AskCreate = serde_json::from_value(bare).unwrap();
    assert!(home.call(&bare).unwrap_err().message.contains("desk ask"));
}

#[test]
fn another_machine_sends_what_its_ask_shows() {
    let home = Home::new("");
    let _server = home.serve();
    let device = home.device();
    device.file("oak.png", "oak");
    post(&device, &["oak.png"]);
    drop(device);
    assert_eq!(shown(&home, "Q1/1/m1").body, b"oak");
}

#[test]
fn copies_wait_for_the_folder_the_user_keeps_them_in() {
    let home = Home::new("[desk]\nmedia = \"drive\"\n");
    let drive = home.config().join("drive");
    let start = || -> Serving { home.serve() };
    let until = |what: &str, is_so: &dyn Fn() -> bool| {
        let started = Instant::now();
        while !is_so() {
            assert!(
                started.elapsed() < PATIENCE,
                "never {what}: {:?}",
                near(&home)
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let status = || String::from_utf8(http(&home, "GET /api/health", b"").body).unwrap();
    let server = start();
    home.file("oak.png", "oak");
    post(&home, &["oak.png"]);
    assert_eq!(shown(&home, "Q1/1/m1").body, b"oak");
    until("said", &|| {
        status().contains("1 copies of what was shown wait")
    });
    std::fs::create_dir(&drive).unwrap();
    until("moved", &|| near(&home).is_empty());
    assert_eq!(shown(&home, "Q1/1/m1").body, b"oak");
    until("done", &|| !status().contains("copies of what was shown"));
    drop(server);

    // The drive is gone, with an empty folder where it was.
    let away = home.config().join("away");
    std::fs::rename(&drive, &away).unwrap();
    std::fs::create_dir(&drive).unwrap();
    let _server = start();
    let page = shown(&home, "Q1/1/m1");
    assert_eq!(page.status, 503, "{}", String::from_utf8_lossy(&page.body));
    home.file("elm.png", "elm");
    post(&home, &["elm.png"]);
    assert!(home.desk(&["show", "Q1"]).contains("oak.png"));
    assert_eq!(shown(&home, "Q2/1/m1").body, b"elm");
    until("said", &|| {
        status().contains("does not hold this desk's media")
    });
    assert!(files(&drive).is_empty());
    std::fs::remove_dir(&drive).unwrap();
    std::fs::rename(&away, &drive).unwrap();
    until("moved", &|| near(&home).is_empty());
    assert_eq!(shown(&home, "Q1/1/m1").body, b"oak");
    assert_eq!(shown(&home, "Q2/1/m1").body, b"elm");
}

/// Each copy that waits is a pipe, so a move stands at it until the test ends
/// it: the server is told to stop while it is at the first.
#[cfg(unix)]
#[test]
fn a_server_told_to_stop_does_not_first_move_every_copy() {
    const COPIES: usize = 40;
    let home = Home::new("[desk]\nmedia = \"drive\"\n");
    std::fs::create_dir_all(home.config().join("drive")).unwrap();
    let folder = home.config().join("data/media/aa");
    std::fs::create_dir_all(&folder).unwrap();
    let (reached, moves) = std::sync::mpsc::channel();
    for number in 0..COPIES {
        let pipe = folder.join(format!("aa{number:062}"));
        assert!(
            Command::new("mkfifo")
                .arg(&pipe)
                .status()
                .unwrap()
                .success()
        );
        let reached = reached.clone();
        // Opens once the server reads it. Those it never reads stay behind.
        std::thread::spawn(move || {
            let held = std::fs::File::options().write(true).open(pipe).unwrap();
            let _ = reached.send(held);
        });
    }
    let mut server = home.serve();
    let first = moves.recv_timeout(PATIENCE).unwrap();
    let pid = server.0.id().to_string();
    assert!(Command::new("kill").arg(&pid).status().unwrap().success());
    drop(first);
    let (mut moved, started) = (1, Instant::now());
    while server.0.try_wait().unwrap().is_none() {
        assert!(started.elapsed() < PATIENCE, "it never stopped");
        if let Ok(next) = moves.recv_timeout(Duration::from_millis(100)) {
            // As slow as a large file to a slow drive.
            std::thread::sleep(Duration::from_millis(100));
            moved += 1;
            drop(next);
        }
    }
    assert!(moved < COPIES, "it moved every copy first");
}

#[test]
fn a_small_picture_is_made_of_a_large_one() {
    let home = Home::new("");
    let _server = home.serve();
    let large = image::RgbaImage::from_pixel(2400, 1000, image::Rgba([200, 40, 40, 255]));
    large.save(home.dir.path().join("large.png")).unwrap();
    home.file("broken.png", "oak");
    post(&home, &["large.png", "broken.png"]);
    let small = |of: &str| {
        http(
            &home,
            &format!("GET {SHOWN_PATH}/desk/{of}?small=true"),
            b"",
        )
    };
    let page = small("Q1/1/m1");
    assert!(
        page.head.contains("content-type: image/jpeg"),
        "{}",
        page.head
    );
    let picture = image::load_from_memory(&page.body).unwrap();
    assert_eq!((picture.width(), picture.height()), (1200, 500));
    // What is no picture after all is shown as it is.
    assert_eq!(small("Q1/1/m2").status, 302);
}

#[cfg(unix)]
#[test]
fn a_clip_is_made_to_play_and_kept_as_posted_too() {
    let home = Home::new("");
    let _server = home.serve();
    home.file("walk.webm", "vp9");
    home.file("plays.mp4", "h264");
    let names = |id: &str| -> Vec<String> {
        let files = ask(&home, id).now.posted.media[0].files.clone();
        files.into_iter().map(|file| file.name).collect()
    };
    let probe = "for last; do :; done\ncase \"$last\" in *plays.mp4) echo h264,yuv420p;; *) echo vp9,yuv420p;; esac";
    home.program("ffprobe", probe);
    home.program("ffmpeg", "for last; do :; done\nprintf made > \"$last\"");
    let (_, said, code) = home.run_alone(&[ASK, &["walk.webm"]].concat());
    assert_eq!((said.as_str(), code), ("", 0));
    assert_eq!(names("Q1"), ["walk.h264.mp4", "walk.webm"]);
    let page = shown(&home, "Q1/1/m1");
    assert!(
        page.head.contains("content-type: video/mp4"),
        "{}",
        page.head
    );
    assert_eq!(page.body, b"made");
    assert_eq!(shown(&home, "Q1/1/m1/walk.webm").body, b"vp9");
    home.run_alone(&[ASK, &["plays.mp4"]].concat());
    assert_eq!(names("Q2"), ["plays.mp4"]);

    home.program("ffmpeg", "echo 'no such stream' >&2\nexit 1");
    let (_, said, code) = home.run_alone(&[ASK, &["walk.webm"]].concat());
    assert!(
        code == 1 && said.contains("could not be made to play: no such stream"),
        "{said}"
    );
    std::fs::remove_dir_all(home.dir.path().join("bin")).unwrap();
    let (out, _, code) = home.run_alone(&[ASK, &["walk.webm"]].concat());
    assert!(code == 0 && out.contains("ffprobe is not on PATH"), "{out}");
    assert_eq!(names("Q3"), ["walk.webm"]);
}

/// Sends a file as the user attaches one, before the answer that names it.
fn attach(home: &Home, text: &str) -> Copied {
    let length = text.len();
    let request = format!("POST {ATTACHED_PATH}?name={text}.txt\nContent-Length: {length}");
    let page = http(home, &request, text.as_bytes());
    serde_json::from_slice(&page.body).unwrap()
}

/// What the copies under `folder` hold, in order.
fn texts(folder: &Path) -> Vec<String> {
    let is_copy = |path: &PathBuf| path.file_name().is_some_and(|name| name.len() == 64);
    let copies = files(folder).into_iter().filter(is_copy);
    let mut texts: Vec<String> = copies
        .map(|path| std::fs::read_to_string(path).unwrap())
        .collect();
    texts.sort();
    texts
}

/// Every copy under `folder` that holds one of `texts` came two days ago.
fn age(folder: &Path, texts: &[&str]) {
    let then = std::time::SystemTime::now() - Duration::from_secs(2 * 24 * 60 * 60);
    for path in files(folder) {
        let text = std::fs::read_to_string(&path).unwrap();
        if texts.contains(&&*text) {
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(then).unwrap();
        }
    }
}

/// An ask from long ago, Q1, as one that came from the program before: it
/// shows "bay", its answer brought "box", and "fig" came with it unnamed.
fn old_ask(home: &Home) {
    let at = "2026-01-02T03:04:00.000+00:00";
    // The desk makes its records, and takes the files.
    let server = home.serve();
    let [bay, r#box, fig] = ["bay", "box", "fig"].map(|text| attach(home, text));
    drop(server);
    let ask = json!({
        "kind": "look", "title": "Lit?", "question": "Lit?",
        "recommend": "", "project": "Lamps", "asked_by": "kim", "options": [],
        "media": [{"id": "m1", "path": "/gone/bay.txt", "files": [bay]}],
        "status": "answered", "comments": [], "marks": [], "round": 1,
        "answer": {"by": "Robin", "verdict": "acknowledge", "options": [], "comment": "", "at": at,
                   "attachments": [r#box]},
        "created_at": at, "updated_at": at,
    });
    let came = json!({"rounds": [ask], "files": {"file-1": fig}, "was": {}}).to_string();
    let db = rusqlite::Connection::open(home.config().join("data/desk.sqlite")).unwrap();
    db.execute(
        "INSERT INTO ask (desk, number, bead) SELECT id, 1, '' FROM desk",
        [],
    )
    .unwrap();
    let record = "INSERT INTO record (desk, change, ask, round, kind, at, content) \
                  SELECT desk, 1, id, 1, 'imported', ?1, ?2 FROM ask";
    db.execute(record, [at, &came]).unwrap();
}

#[test]
fn a_file_from_before_the_first_ask_is_not_cleared_away() {
    let home = Home::new("");
    let folder = home.config().join("data/media");
    let server = home.serve();
    attach(&home, "fir");
    drop(server);
    age(&folder, &["fir"]);
    let _server = home.serve();
    home.file("oak.txt", "oak");
    post(&home, &["oak.txt"]);
    let place = tempfile::tempdir().unwrap();
    home.desk(&["backup", place.path().join("one").to_str().unwrap()]);
    assert_eq!(texts(&folder), ["fir", "oak"]);
}

#[test]
fn a_file_no_ask_or_answer_names_is_cleared_away_after_a_day() {
    for is_elsewhere in [false, true] {
        let home = Home::new(if is_elsewhere {
            "[desk]\nmedia = \"drive\"\n"
        } else {
            ""
        });
        let folder = home
            .config()
            .join(if is_elsewhere { "drive" } else { "data/media" });
        if is_elsewhere {
            std::fs::create_dir(&folder).unwrap();
        }
        let holds = |what: &str, wanted: &[&str]| {
            home.until(what, || {
                let mut wanted = [&["bay", "box", "fig"], wanted].concat();
                wanted.sort_unstable();
                texts(&folder) == wanted && (!is_elsewhere || near(&home).is_empty())
            });
        };
        old_ask(&home);
        let server = home.serve();
        // Shown by a round that is no longer the current one; attached to an
        // answer; and two that nothing names, one of them new.
        home.file("oak.txt", "oak");
        home.file("elm.txt", "elm");
        post(&home, &["oak.txt"]);
        home.desk(&[ASK, &["elm.txt", "--round", "Q2"]].concat());
        let ash = attach(&home, "ash");
        let answer = json!({"id": "Q2", "round": 2, "verdict": "send back", "comment": "This.", "attachments": [ash]});
        let answer: AskAnswer = serde_json::from_value(answer).unwrap();
        home.call(&answer).unwrap();
        attach(&home, "fir");
        attach(&home, "yew");
        holds("all came", &["ash", "elm", "fir", "oak", "yew"]);
        drop(server);
        age(&folder, &["ash", "bay", "box", "elm", "fig", "fir", "oak"]);
        let server = home.serve();
        holds("the old one went", &["ash", "elm", "oak", "yew"]);

        // At a backup too, but for one that somebody has just asked for: the
        // command that posts sends no file the desk says it has.
        let place = tempfile::tempdir().unwrap();
        attach(&home, "fir");
        holds("it came", &["ash", "elm", "fir", "oak", "yew"]);
        drop(server);
        let _server = home.serve();
        let backup = |name: &str| {
            home.desk(&["backup", place.path().join(name).to_str().unwrap()]);
        };
        age(&folder, &["fir", "yew"]);
        let yew = home.file("yew.txt", "yew");
        let hash =
            ahjo_desk_server::hash(&mut std::fs::File::open(yew).unwrap(), &mut std::io::sink());
        let asked = ahjo_desk_contract::MediaCheck {
            hashes: vec![hash.unwrap()],
        };
        assert!(home.call(&asked).unwrap().missing.is_empty());
        backup("one");
        let kept = ["ash", "bay", "box", "elm", "fig", "oak", "yew"];
        assert_eq!(texts(&folder), kept);
        assert_eq!(texts(&place.path().join("one")), kept[..6], "named ones");
        assert_eq!(shown(&home, "Q1/1/m1").body, b"bay");
        let answer = ask(&home, "Q1").now.answer.unwrap();
        assert_eq!(answer.attachments[0].name, "box.txt");
        post(&home, &["yew.txt"]);
        assert_eq!(shown(&home, "Q3/1/m1").body, b"yew");
    }
}
