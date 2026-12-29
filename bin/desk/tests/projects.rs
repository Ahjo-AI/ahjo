//! A desk for each of many projects, and the hands jobs of one: the
//! project's own check, through `desk` and a fresh folder.

mod home;

use std::path::Path;

use ahjo_desk_contract::{
    Ask, AskAnswer, AskDone, AskMark, AskTake, AskWait, DeskList, DesksListed, UntoldList, Verdict,
    World,
};
use home::Home;
use serde_json::json;

/// Two desks: the yard's, whose repo holds other projects, and the boats'.
const YARD: &str = "[desk]\nuser = \"Robin\"\n\
    [desk.desks.yard]\nprefix = \"Y\"\nrepo = \"~/yard\"\nstores = { oil = \"~/yard/oil\" }\n\
    [desk.desks.boats]\nname = \"Boats\"\nprefix = \"B\"\nrepo = \"~/yard/boats\"\nwork = \"~/boats-work\"\n";

fn folder(home: &Home, path: &str) {
    std::fs::create_dir_all(home.dir.path().join(path)).unwrap();
}

#[test]
fn a_command_finds_the_desk_of_the_project_it_runs_in() {
    let home = Home::new(YARD);
    for path in [
        "yard/.beads",
        "yard/gate",
        "yard/boats/.beads",
        "yard/boats/hull",
        "yard/oil/.beads",
        "yard/oil/cans",
        "yard/rope/.beads",
        "boats-work/in",
        "elsewhere",
        // A worktree of the boats', which is in no project's folder.
        "trees/hull/keel",
        "yard/boats/.git/worktrees/hull",
    ] {
        folder(&home, path);
    }
    let git = home.dir.path().join("yard/boats/.git/worktrees/hull");
    let said = format!("gitdir: {}\n", git.display());
    std::fs::write(home.dir.path().join("trees/hull/.git"), said).unwrap();
    home.beads(&["oil-1"]);
    let _server = home.serve_on("yard");

    let mut asked = [0, 0];
    for (path, desk) in [
        ("yard", 0),
        ("yard/gate", 0),
        ("yard/boats/hull", 1),
        ("boats-work/in", 1),
        ("trees/hull/keel", 1),
        ("yard/oil/cans", 0),
    ] {
        let mut ask = home.command(&["ask", "--bead", "oil-1", "--title", path]);
        let (out, err, code) = home::ran(ask.current_dir(home.dir.path().join(path)));
        assert_eq!((code, err.as_str()), (0, ""), "{path}");
        asked[desk] += 1;
        let id = format!("{}{} ", ["Y", "B"][desk], asked[desk]);
        assert!(out.starts_with(&id), "{path}: {out}");
    }
    // Outside every project, and in one with issues of its own that no desk
    // names.
    for path in ["elsewhere", "yard/rope"] {
        let mut list = home.command(&["list"]);
        let (_, err, code) = home::ran(list.current_dir(home.dir.path().join(path)));
        assert_eq!(code, 1, "{path}");
        assert!(
            err.contains("run inside a project or pass --project (boats, yard)"),
            "{err}"
        );
    }
    let mut named = home.command(&["list", "--project", "boats"]);
    let (out, ..) = home::ran(named.current_dir(home.dir.path().join("elsewhere")));
    assert_eq!(out.lines().count(), 3, "{out}");
}

#[test]
fn an_ask_is_found_by_its_words_on_every_desk() {
    let side = "[desk.desks.side]\nprefix = \"S\"\nunlisted = true\n";
    let home = Home::new(&format!("{YARD}{side}"));
    folder(&home, "yard/oil");
    folder(&home, "yard/boats");
    home.beads(&["oil-1"]);
    let _server = home.serve_on("yard");
    let long = format!(
        "# Ropes\n\n{} the Hemp one creaks {}\n",
        "so ".repeat(60),
        "on ".repeat(60)
    );
    std::fs::write(home.dir.path().join("ropes.md"), long).unwrap();
    let ask = |desk: &str, title: &str, more: &[&str]| {
        let words = [
            "ask",
            "--project",
            desk,
            "--bead",
            "oil-1",
            "--title",
            title,
        ];
        home.desk(&[&words, more].concat());
    };
    ask("yard", "Which gate?", &["--option", "Ash — it creaks less"]);
    ask("boats", "Which rope?", &["--text", "ropes.md"]);
    ask("side", "Which creaks?", &[]);
    home.desk(&[
        "reply",
        "Y1",
        "Ash creaks too",
        "--author",
        "lead",
        "--project",
        "yard",
    ]);
    // What an older round said is found too, and the last changed is first.
    ask("yard", "And the hinge?", &["--round", "Y1"]);

    let found = home.desk(&["search", "CREAKS"]);
    let lines: Vec<&str> = found.lines().collect();
    assert_eq!(lines.len(), 4, "{found}");
    assert_eq!(
        lines[0],
        "Y1 look oil-1 open: And the hinge? · 0 comments · 0 marks"
    );
    assert!(
        ["  it creaks less", "  Ash creaks too"].contains(&lines[1]),
        "{found}"
    );
    assert!(lines[2].starts_with("B1 look"), "{found}");
    assert!(
        lines[3].starts_with("  …") && lines[3].contains("the Hemp one creaks on"),
        "{found}"
    );
    assert!(lines[3].chars().count() < 170, "{found}");

    // Every word is in it, though not in one line.
    assert!(home.desk(&["search", "hemp", "which"]).starts_with("B1 "));
    assert_eq!(
        home.desk(&["search", "hemp", "gate"]),
        "No ask holds all these words.\n"
    );
    assert!(
        home.desk(&["search", "creaks", "--project", "side"])
            .starts_with("S1 ")
    );
    assert_eq!(home.run(&["search"]).2, 2);
}

#[test]
fn asks_are_exported_whole() {
    let home = Home::new("");
    let _server = home.serve();
    for title in ["One", "Two", "Three"] {
        home.desk(&["ask", "--bead", "oil-1", "--title", title]);
    }
    home.desk(&["close", "Q2"]);
    let whole = home.desk(&["export"]);
    let heads: Vec<&str> = whole
        .lines()
        .filter(|line| line.starts_with("## "))
        .collect();
    assert_eq!(
        heads,
        [
            "## Q1 round 1 look oil-1 open: One",
            "## Q2 round 1 look oil-1 closed: Two",
            "## Q3 round 1 look oil-1 open: Three",
        ]
    );
    let open = home.desk(&["export", "--open", "--json"]);
    let open: Vec<Ask> = serde_json::from_str(&open).unwrap();
    assert_eq!(
        open.iter().map(|ask| &*ask.id).collect::<Vec<_>>(),
        ["Q1", "Q3"]
    );
    assert!(home.desk(&["export", "Q2"]).starts_with("## Q2 "));
    let (_, err, code) = home.run(&["export", "Q2", "Q9"]);
    assert_eq!((err.as_str(), code), ("desk: Unknown asks: Q9\n", 1));

    let changed = open[1].now.updated_at.clone();
    let since = home.desk(&["export", "--since", &changed]);
    assert!(
        !since.contains("## Q1 ") && since.contains("## Q3 "),
        "{since}"
    );
    assert_eq!(home.desk(&["export", "--since", "2999-01-01"]), "\n");
    assert_eq!(home.run(&["export", "--since", "soon"]).2, 2);
}

#[test]
fn a_desk_gives_its_world() {
    let colours = "ground = \"#101820\"\nraised = \"#182430\"\nline = \"#304050\"\n\
                   ink = \"#f0f0e0\"\ndim = \"#90a0a0\"\n";
    let listed = |world: &str| -> Result<DesksListed, String> {
        let home = Home::new(&format!("{YARD}[desk.desks.boats.world]\n{world}"));
        let (_, err, code) = home.try_to_serve();
        if code != 0 {
            return Err(err);
        }
        let _server = home.serve_on("yard");
        Ok(home.call(&DeskList::default()).unwrap())
    };
    let desks = listed(&format!(
        "{colours}selection = \"#eee7d338\"\nair = \"mist\"\nread = 17.5\npaintings = {{ stage = \
         \"art/stage.jpg\", band = \"art/band.jpg\", loop = \"art/stage.mp4\" }}\n"
    ));
    let desks = desks.unwrap().desks;
    let keys: Vec<&str> = desks.iter().map(|desk| desk.key.as_str()).collect();
    assert_eq!(keys, ["boats", "yard"]);
    assert_eq!(
        (desks[0].name.as_str(), desks[0].prefix.as_str()),
        ("Boats", "B")
    );
    assert!(desks[0].repo.as_ref().unwrap().ends_with("yard/boats"));
    let World {
        ground,
        read,
        air,
        paintings,
        ..
    } = desks[0].world.clone().unwrap();
    assert_eq!(
        (ground.as_str(), read, air.as_str()),
        ("#101820", Some(17.5), "mist")
    );
    assert_eq!(paintings, ["band", "stage", "loop"]);
    assert_eq!(desks[1].world, None);
    for wrong in [
        "ink = \"white\"",
        "light = \"gold\"",
        "selection = \"#ffffff1\"",
        "title = 300",
        "air = \"rain\"",
        "sound = \"on\"",
        "painting = \"../elsewhere.png\"",
        "painting = \"/etc/passwd\"",
        "paintings = { wall = \"a.png\" }",
        "display = [\"\"]",
    ] {
        let colours = match wrong.starts_with("ink") {
            true => colours.replace("ink", "#"),
            false => colours.to_owned(),
        };
        assert!(listed(&format!("{colours}{wrong}\n")).is_err(), "{wrong}");
    }
}

/// A check that passes when `out/` holds a file named ok, and that waits
/// while the job's folder holds one named wait.
#[cfg(unix)]
const CHECK: &str = r#"
echo $$ > "$2/pid"
while [ -e "$2/wait" ]; do sleep 0.02; done
[ "$1$3" = "strict--json" ] || { echo "given $*" >&2; exit 3; }
[ -e "$2/broken" ] && { echo "job.json is missing" >&2; exit 1; }
echo looking
if [ -e "$2/out/ok" ]
then echo '{"ok": true, "summary": "PASS: 2 checks", "lines": [{"ok": true, "text": "out/ holds ok"}]}'
else echo '{"ok": false, "summary": "FAIL: no ok", "lines": [{"ok": false, "text": "out/ has no ok: upload it"}, {"ok": true, "text": "a note"}]}'; exit 1
fi
"#;

#[cfg(unix)]
fn with_jobs() -> Home {
    let home = Home::new(
        "[desk]\nuser = \"Robin\"\n[desk.desks.desk]\nprefix = \"Q\"\nrepo = \"~\"\nwork = \"~/work\"\n\
         [desk.desks.desk.hands]\ncheck = [\"sh\", \"check.sh\", \"strict\"]\n\
         files = \"https://files.example/?path=\"\nguide = \"https://guide.example\"\n",
    );
    for path in ["work/fit the hood/in", "work/fit the hood/out", "work/bare"] {
        folder(&home, path);
    }
    std::fs::write(home.dir.path().join("check.sh"), CHECK).unwrap();
    home
}

#[cfg(unix)]
const JOB: &[&str] = &[
    "ask",
    "--bead",
    "oil-1",
    "--kind",
    "hands",
    "--title",
    "Fit the hood",
    "--folder",
    "work/fit the hood",
];

#[cfg(unix)]
fn touch(job: &Path, name: &str) {
    std::fs::write(job.join(name), "").unwrap();
}

#[cfg(unix)]
#[test]
fn a_job_that_fails_its_check_stays_open_with_the_reasons_and_passes_later() {
    let home = with_jobs();
    let _server = home.serve();
    let real = home.dir.path().canonicalize().unwrap();
    let job = real.join("work/fit the hood");
    assert!(home.desk(JOB).starts_with("Q1 "));
    let asked = format!(
        "Q1 round 1 hands oil-1 open: Fit the hood\nJob folder: {} (in/, out/)\n",
        job.display()
    );
    assert_eq!(home.desk(&["show", "Q1"]), asked);

    let failed = format!("{asked}Check: FAIL: no ok\n  FAIL out/ has no ok: upload it\n");
    assert_eq!(home.desk(&["done", "Q1"]), failed);
    let shown: Ask = serde_json::from_str(&home.desk(&["show", "Q1", "--json"])).unwrap();
    let links = shown.links.unwrap();
    let out = links.to.unwrap();
    assert!(out.starts_with("https://files.example/?path=/"), "{out}");
    assert!(out.ends_with("/work/fit%20the%20hood/out"), "{out}");
    assert_eq!(links.guide.unwrap(), "https://guide.example");

    // One that cannot run has not passed, and says why.
    touch(&job, "broken");
    let shown = home.desk(&["done", "Q1"]);
    assert!(
        shown.contains(" open: ") && shown.contains("could not run (job.json is missing)"),
        "{shown}"
    );
    std::fs::remove_file(job.join("broken")).unwrap();

    touch(&job, "out/ok");
    let passed = home.desk(&["done", "Q1"]);
    assert!(
        passed.contains("hands oil-1 answered: Fit the hood"),
        "{passed}"
    );
    assert!(
        passed.contains("Robin (on the command line): done, PASS: 2 checks\n"),
        "{passed}"
    );
    let (_, err, code) = home.run(&["done", "Q1"]);
    assert_eq!((err.as_str(), code), ("desk: Q1 is answered\n", 1));
    assert_eq!(home.desk(&["wait", "Q1", "--timeout", "0"]), passed);
}

/// A Desk app that sends a Done may end before the check does: the desk keeps
/// that the session is to be told, once there is an answer (ahjo-5rhb).
#[cfg(unix)]
#[test]
fn a_done_is_to_be_told_once_its_check_passes() {
    let home = with_jobs();
    let _server = home.serve();
    let real = home.dir.path().canonicalize().unwrap();
    let job = real.join("work/fit the hood");
    home.desk(JOB);
    let take = AskTake {
        desk: None,
        ids: vec!["Q1".into()],
        session: "hood-fitter".into(),
        tmux: None,
    };
    home.call(&take).unwrap();
    let done = || {
        let done = AskDone {
            desk: None,
            id: "Q1".into(),
            round: 1,
            comment: String::new(),
            via: None,
            to_tell: true,
        };
        home.call(&done).unwrap();
        let wait = AskWait {
            desk: None,
            id: "Q1".into(),
            seconds: None,
            checked: true,
        };
        let is_ok = home.call(&wait).unwrap().now.check.unwrap().ok;
        let untold = home.call(&UntoldList { desk: None }).unwrap().asks;
        let whom: Vec<String> = untold.into_iter().map(|it| it.session).collect();
        (is_ok, whom)
    };
    assert_eq!(done(), (false, vec![]), "nothing is answered");
    touch(&job, "out/ok");
    assert_eq!(done(), (true, vec!["hood-fitter".to_owned()]));
}

#[cfg(unix)]
#[test]
fn a_check_runs_once_at_a_time_and_ends_with_the_desk() {
    let home = with_jobs();
    let job = home.dir.path().join("work/fit the hood");
    touch(&job, "wait");
    touch(&job, "out/ok");
    let done = |round| AskDone {
        desk: None,
        id: "Q1".into(),
        round,
        comment: " a bit long ".into(),
        via: None,
        to_tell: false,
    };
    {
        let _server = home.serve();
        home.desk(JOB);
        let running = home.call(&done(1)).unwrap().now;
        assert!(running.check.unwrap().running && running.answer.is_none());
        let again = home.call(&done(1)).unwrap_err();
        assert_eq!(again.message, "The check is already running");
        assert!(
            home.desk(&["show", "Q1"])
                .contains("Check: running since 2")
        );
    }
    // The desk was killed while it ran: its next start says so.
    std::fs::remove_file(job.join("wait")).unwrap();
    let _server = home.serve();
    let shown = home.desk(&["show", "Q1"]);
    assert!(
        shown.contains("open: ") && shown.contains("Check: The check did not finish"),
        "{shown}"
    );

    // What the user said with Done is the answer's.
    home.call(&done(1)).unwrap();
    let wait = AskWait {
        desk: None,
        id: "Q1".into(),
        seconds: None,
        checked: true,
    };
    let passed = home.call(&wait).unwrap().now;
    let answer = passed.answer.unwrap();
    assert_eq!(
        (answer.verdict, answer.comment.as_str()),
        (Verdict::Acknowledge, "a bit long")
    );

    use home::{PATIENCE, ran};
    use std::time::{Duration, Instant};
    // A round posted while a check runs is another job: what that finds is
    // nothing to it.
    touch(&job, "wait");
    home.desk(&["ask", "--round", "Q1", "--title", "Fit it again"]);
    std::fs::remove_file(job.join("pid")).unwrap();
    home.call(&done(2)).unwrap();
    let started = Instant::now();
    let pid = loop {
        let pid = std::fs::read_to_string(job.join("pid")).unwrap_or_default();
        if pid.ends_with('\n') {
            break pid.trim().to_owned();
        }
        assert!(started.elapsed() < PATIENCE, "the check never started");
        std::thread::sleep(Duration::from_millis(5));
    };
    home.desk(&["ask", "--round", "Q1", "--title", "And again"]);
    // It ends at once, though what it waits for has not come. One that has
    // ended keeps its number, as a zombie, until the desk collects it.
    let is_running = || {
        let state = ran(std::process::Command::new("ps").args(["-o", "stat=", "-p", &pid])).0;
        !state.is_empty() && !state.trim_start().starts_with('Z')
    };
    while is_running() {
        assert!(started.elapsed() < PATIENCE, "the old check runs on");
        std::thread::sleep(Duration::from_millis(5));
    }
    std::fs::remove_file(job.join("wait")).unwrap();
    home.call(&done(3)).unwrap();
    let now = home.call(&wait).unwrap();
    assert_eq!((now.now.round, now.now.check.unwrap().ok), (3, true));
    assert_eq!(
        (now.history[1].check.clone(), now.history[1].answer.clone()),
        (None, None)
    );
}

#[cfg(unix)]
#[test]
fn a_hands_job_is_in_the_work_folder_and_only_done_answers_it() {
    let home = with_jobs();
    let _server = home.serve();
    for (flags, said) in [
        (
            ["--kind", "hands", "--folder", "."],
            "The job folder must be under",
        ),
        (
            ["--kind", "hands", "--folder", "work/bare"],
            "needs in/ and out/ folders",
        ),
        (
            ["--kind", "look", "--folder", "work/bare"],
            "Only a hands ask has a job folder",
        ),
        (
            ["--kind", "hands", "--question", "x"],
            "Job folder cannot be empty",
        ),
    ] {
        let ask = ["ask", "--bead", "oil-1", "--title", "T"];
        let (out, err, code) = home.run(&[&ask[..], &flags].concat());
        assert_eq!((out.as_str(), code), ("", 1), "{flags:?}");
        assert!(err.contains(said), "{err}");
    }
    home.desk(JOB);
    let answer = |id: &str, verdict| AskAnswer {
        desk: None,
        id: id.into(),
        round: 1,
        stored: 0,
        revision: None,
        verdict,
        options: Vec::new(),
        comment: "no licence".into(),
        answers: std::collections::BTreeMap::new(),
        attachments: Vec::new(),
        marks: None,
        via: None,
        to_tell: false,
    };
    let refused = home.call(&answer("Q1", Verdict::Accept)).unwrap_err();
    assert!(
        refused.message.contains("answered with Done"),
        "{}",
        refused.message
    );
    home.call(&answer("Q1", Verdict::SendBack)).unwrap();
    assert!(
        home.desk(&["show", "Q1"])
            .contains("Robin: can't do this — \"no licence\"")
    );
    home.desk(&["ask", "--bead", "oil-1", "--title", "T"]);
    let (_, err, _) = home.run(&["done", "Q2"]);
    assert_eq!(err, "desk: Only a hands job has a check\n");

    // One with questions is answered as a grilling round, and stays a job.
    let file = json!({"bead": "oil-1", "kind": "hands", "title": "T", "folder": "work/fit the hood",
        "questions": [{"title": "Which first?", "options": [{"name": "Oak"}, {"name": "Ash"}]}]});
    std::fs::write(home.dir.path().join("ask.json"), file.to_string()).unwrap();
    home.desk(&["ask", "--file", "ask.json"]);
    let mut grill = answer("Q3", Verdict::Grill);
    let picked = json!({"q1": {"pick": "Ash"}});
    grill.answers = serde_json::from_value(picked).unwrap();
    let answered = home.call(&grill).unwrap().now;
    assert_eq!(answered.posted.kind, "hands");
    assert_eq!(
        answered.answer.unwrap().answers["q1"].pick.as_deref(),
        Some("Ash")
    );
}

/// A picture of one colour, as `file` in the home.
fn picture(home: &Home, file: &str, (wide, tall): (u32, u32)) {
    let grey = image::RgbImage::from_pixel(wide, tall, image::Rgb([40, 40, 40]));
    grey.save(home.dir.path().join(file)).unwrap();
}

/// What `show` says of each picture with marks: its id and the file it is
/// drawn in.
fn drawn(shown: &str) -> Vec<(String, image::RgbImage)> {
    let named = shown
        .lines()
        .filter_map(|line| line.strip_prefix("Composite "));
    let read = |line: &str| {
        let (id, file) = line.split_once(": ").unwrap();
        (id.to_owned(), image::open(file).unwrap().to_rgb8())
    };
    named.map(read).collect()
}

#[test]
fn the_users_marks_are_drawn_on_the_pictures() {
    let home = Home::new("");
    let _server = home.serve();
    picture(&home, "gate.png", (800, 500));
    picture(&home, "wide.png", (3200, 500));
    std::fs::write(home.dir.path().join("page.html"), "<p>Oak</p>").unwrap();
    home.desk(&[
        "ask",
        "--bead",
        "oil-1",
        "--title",
        "T",
        "--media",
        "gate.png",
        "wide.png",
        "page.html",
        "gate.png",
    ]);
    assert!(drawn(&home.desk(&["show", "Q1"])).is_empty());
    let mark = |marks: serde_json::Value| {
        let asked = json!({"id": "Q1", "round": 1, "marks": marks});
        let asked: AskMark = serde_json::from_value(asked).unwrap();
        home.call(&asked).unwrap();
        drawn(&home.desk(&["show", "Q1"]))
    };
    let kind = |id: &str, kind: &str, media: &str, points: serde_json::Value| json!({"id": id, "kind": kind, "media": media, "points": points, "color": "#f2b85c"});
    let mut stamp = kind("s", "stamp", "m1", json!([[0.9, 0.5]]));
    stamp["stamp"] = "keep".into();
    let mut pin = kind("p", "pin", "m2", json!([[0.5, 0.5]]));
    pin["text"] = "Not <b>this</b> & ".repeat(40).into();
    let marks = json!([
        kind("b", "box", "m1", json!([[0.2, 0.3], [0.6, 0.7]])),
        stamp,
        pin,
        kind("h", "pin", "m3", json!([[0.5, 0.5]])),
    ]);
    let pictures = mark(marks.clone());
    let ids: Vec<&str> = pictures.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(ids, ["m1", "m2", "m3"]);
    let is_marked = |picture: &image::RgbImage, x, y| picture.get_pixel(x, y).0 == [242, 184, 92];
    let gate = &pictures[0].1;
    // The box's left edge, and nothing in it or beside it; the heart.
    assert!(is_marked(gate, 160, 250) && is_marked(gate, 720, 250));
    assert!(!is_marked(gate, 300, 250) && !is_marked(gate, 140, 250));
    // Under the picture, a line for its name and each mark, then room.
    assert_eq!(gate.dimensions(), (800, 500 + 3 * 26 + 20));
    // One too wide is made smaller, and its long words go on below it.
    let wide = &pictures[1].1;
    assert!(
        wide.width() == 1600 && wide.height() > 250 + 6 * 26,
        "{:?}",
        wide.dimensions()
    );
    // What is no picture still shows what was said.
    assert_eq!(pictures[2].1.dimensions(), (1000, 600 + 2 * 26 + 20));

    // They are drawn once, and again when a mark changes.
    let kept = || {
        std::fs::read_dir(home.config().join("data/drawn"))
            .unwrap()
            .count()
    };
    assert_eq!((mark(marks).len(), kept()), (3, 3));
    mark(json!([kind(
        "b",
        "box",
        "m1",
        json!([[0.2, 0.3], [0.5, 0.7]])
    )]));
    assert_eq!(kept(), 4);
    // What becomes of the file it was posted from changes nothing.
    picture(&home, "gate.png", (400, 300));
    std::fs::remove_dir_all(home.config().join("data/drawn")).unwrap();
    let again = drawn(&home.desk(&["show", "Q1"]));
    assert_eq!((again[0].1.width(), kept()), (800, 1));
}

#[cfg(unix)]
#[test]
fn a_clip_is_drawn_once_for_each_moment_marked() {
    let home = Home::new("");
    let bin = home.dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    picture(&home, "bin/frame.png", (640, 360));
    let ffmpeg =
        "case \"$4 $8\" in \"1.5 file:/\"*) ;; *) exit 1;; esac\ncat \"${0%/*}/frame.png\"";
    home.program("ffmpeg", ffmpeg);
    home.file("walk.mp4", "clip");
    let _server = home.serve_with_path(&format!("{}:/usr/bin:/bin", bin.display()));
    let (_, said, code) = home.run_alone(&[
        "ask", "--bead", "oil-1", "--title", "T", "--media", "walk.mp4",
    ]);
    assert_eq!((said.as_str(), code), ("", 0));
    let pin = |id: &str, time: f64| json!({"id": id, "kind": "pin", "media": "m1", "points": [[0.5, 0.5]], "time": time});
    let asked =
        json!({"id": "Q1", "round": 1, "marks": [pin("a", 7.), pin("b", 1.5), pin("c", 1.5)]});
    let asked: AskMark = serde_json::from_value(asked).unwrap();
    home.call(&asked).unwrap();
    let pictures = drawn(&home.desk(&["show", "Q1"]));
    // The frame with its two marks, then the one that could not be had.
    let tall = (360 + 3 * 26 + 20) + (600 + 2 * 26 + 20);
    assert_eq!(pictures[0].1.dimensions(), (1000, tall));

    // One that failed is tried at the next call, and once had, kept.
    home.program("ffmpeg", "cat \"${0%/*}/frame.png\"");
    let again = drawn(&home.desk(&["show", "Q1"]));
    let whole = (360 + 3 * 26 + 20) + (360 + 2 * 26 + 20);
    assert_eq!(again[0].1.height(), whole);
    home.program("ffmpeg", "exit 1");
    let kept = drawn(&home.desk(&["show", "Q1"]));
    assert_eq!(kept[0].1.height(), whole);

    // No more than twelve of them, which it says.
    let marks: Vec<_> = (0..30)
        .map(|at| pin(&format!("n{at}"), f64::from(at)))
        .collect();
    let asked = json!({"id": "Q1", "round": 1, "marks": marks});
    let asked: AskMark = serde_json::from_value(asked).unwrap();
    home.call(&asked).unwrap();
    let pictures = drawn(&home.desk(&["show", "Q1"]));
    assert_eq!(pictures[0].1.height(), 12 * (600 + 2 * 26 + 20));
}
