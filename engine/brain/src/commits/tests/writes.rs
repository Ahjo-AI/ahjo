//! The brain's own writes, interrupted at every step and met by an editor at
//! every step. What people did is written down outside the program, and all
//! of it must be somewhere that people find it.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{Read as _, Seek, Write as _};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Mutex;

use super::{Repository, Turn, WATCH, patient, settle, when};
use crate::commits::git::Repo;
use crate::commits::queue::in_line;
use crate::commits::{Settle, folder};
use crate::writes::version;
use crate::{Brain, From, Message, Written};

const KNOTS: &str = "notes/knots.md";
const GUIDE: &str = "notes/loops/guide.md";
const RIG: &str = "notes/rig.md";
const HULL: &str = "notes/hull.md";
const ALONE: &str = "notes/alone.md";
const LOG: &str = "notes/log.md";
const FRESH: &str = "notes/made/fresh.md";

/// The pages there are before anything is written.
const BEFORE: &[(&str, &str)] = &[
    (KNOTS, "# Knots\n\nPart of [the rig](rig.md).\n"),
    (
        RIG,
        "# Rig\n\nSee [[knots]] and [the list](knots.md#bow).\n",
    ),
    (HULL, "# Hull\n\nTied with [[knots|a knot]].\n"),
    (ALONE, "# Alone\n"),
    (
        LOG,
        "# Log\n\n<!-- expires: 2001-01-01 -->\nFrayed.\n\nHolds.\n",
    ),
];

/// Files by path, each with its text or none.
type Files = &'static [(&'static str, Option<&'static str>)];

/// What can be done, and each file it touches as it is after, if it is.
const DOES: &[(&str, Files)] = &[
    ("over", &[(ALONE, Some("# Alone\n\nRewritten.\n"))]),
    ("edit", &[(ALONE, Some("# Alone\n\nEdited.\n"))]),
    ("new", &[(FRESH, Some("# Fresh\n"))]),
    ("delete", &[(ALONE, None)]),
    (
        "expire",
        &[
            (LOG, Some("# Log\n\nHolds.\n")),
            (
                "expired/notes/log-parts.md",
                Some(
                    "---\nsummary: \"Expired parts from log\"\norigin: expiry-archive\n\
                     expired_on: 2001-01-01\nexpired_from: \"notes/log.md\"\n---\n\
                     # Expired parts from log\n\n\
                     <!-- archived expiry part 1 -->\n## Expired 2001-01-01 — Log\n\n\
                     Source: [[log]] (notes/log.md)\n\nFrayed.\n",
                ),
            ),
        ],
    ),
    (
        "move",
        &[
            (KNOTS, None),
            (GUIDE, Some("# Knots\n\nPart of [the rig](../rig.md).\n")),
            (HULL, Some("# Hull\n\nTied with [[guide|a knot]].\n")),
            (
                RIG,
                Some("# Rig\n\nSee [[guide]] and [the list](loops/guide.md#bow).\n"),
            ),
        ],
    ),
];

/// Every point a write may be at, in order.
const POINTS: &[&str] = &[
    "planned to",
    "checked",
    "planned",
    "journaled",
    "linked",
    "built",
    "taken",
    "about to be placed",
    "placed",
    "noted",
    "moved",
    "indexed",
    "released",
    "done",
    "kept",
];

pub fn run(brain: &Brain, does: &str) -> Result<Written, ahjo_core::Error> {
    let base = |path: &str| version(text_of(path).as_bytes());
    match does {
        "over" => {
            let text = after("over", ALONE).unwrap();
            brain.write(ALONE, text, "a write", From::Version(&base(ALONE)))
        }
        "edit" => {
            let edit = ("# Alone\n".to_owned(), "# Alone\n\nEdited.\n".to_owned());
            brain.edit("alone", &[edit], "a write")
        }
        "new" => brain.write(FRESH, "# Fresh\n", "a write", From::Nothing),
        "delete" => brain.delete("alone", "a write", Some(&base(ALONE))),
        "expire" => {
            (brain.archive_parts(LOG, &crate::expiry::today(), false)).map(|(written, _)| written)
        }
        "clear" => brain.clear(None).map(|_| Written::default()),
        "move" => brain.move_page("knots", GUIDE, "a write", Some(&base(KNOTS))),
        _ => panic!("{does}"),
    }
}

fn text_of(path: &str) -> &'static str {
    (BEFORE.iter()).find(|(known, _)| *known == path).unwrap().1
}

fn before(path: &str) -> Option<&'static str> {
    (BEFORE.iter())
        .find(|(known, _)| *known == path)
        .map(|(_, text)| *text)
}

fn files_of(does: &str) -> Files {
    DOES.iter().find(|(known, _)| *known == does).unwrap().1
}

fn after(does: &str, path: &str) -> Option<&'static str> {
    (files_of(does).iter())
        .find(|(known, _)| *known == path)
        .unwrap()
        .1
}

/// What people did, as they know it: what must be somewhere afterwards.
#[derive(Default)]
struct Ledger {
    commits: Vec<String>,
    /// Lines of `git ls-files --stage`.
    staged: Vec<String>,
    edits: Vec<String>,
}

struct Desk {
    home: Repository,
    ledger: Ledger,
    /// Pages that were open in an editor before anything began.
    open: BTreeMap<&'static str, File>,
}

impl Desk {
    fn new(sub: &'static str) -> Desk {
        let home = Repository::new(sub);
        for (path, text) in BEFORE {
            let file = home.pages().join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        home.git(&["add", "-A"]);
        home.git(&["commit", "-q", "-m", "pages"]);
        // Somebody's own work, staged and since edited.
        home.write("other", "staged");
        home.git(&["add", "other.md"]);
        let ledger = Ledger {
            commits: vec![home.git(&["rev-parse", "HEAD"])],
            staged: vec![home.git(&["ls-files", "--stage", "other.md"])],
            edits: Vec::new(),
        };
        let open = (BEFORE.iter())
            .map(|(path, _)| {
                let file = File::options()
                    .read(true)
                    .write(true)
                    .open(home.pages().join(path));
                (*path, file.unwrap())
            })
            .collect();
        let mut desk = Desk { home, ledger, open };
        desk.home.write("other", "edited since");
        desk.ledger.edits.push(Repository::text("edited since"));
        desk
    }

    fn file(&self, path: &str) -> PathBuf {
        self.home.pages().join(path)
    }

    fn now(&self, path: &str) -> Option<String> {
        fs::read_to_string(self.file(path)).ok()
    }

    /// What somebody saves over, they saw and gave up.
    fn typed(&mut self, over: Option<String>, text: &str) {
        self.ledger.edits.retain(|edit| Some(edit) != over.as_ref());
        self.ledger.edits.push(text.to_owned());
    }

    /// Somebody saves `text` as the page at `path`.
    fn save(&mut self, path: &str, text: &str) {
        let over = self.now(path);
        self.typed(over, text);
        save_as(&self.file(path), text);
    }

    /// The same into the file that was open since the start.
    fn save_open(&mut self, path: &str, text: &str) {
        let (mut open, mut over) = (&self.open[path], String::new());
        open.rewind().unwrap();
        open.read_to_string(&mut over).unwrap();
        self.typed(Some(over), text);
        save_into(&self.open[path], text);
    }

    /// Finds everything in the ledger.
    #[track_caller]
    fn check(&self, at: &str) {
        self.home.is_whole();
        for commit in &self.ledger.commits {
            self.home
                .git(&["merge-base", "--is-ancestor", commit, "HEAD"]);
        }
        let staged = self.home.git(&["ls-files", "--stage"]);
        for line in &self.ledger.staged {
            assert!(staged.lines().any(|known| known == line), "{at}: {line}");
        }
        let (kept, _) = crate::commits::kept(&self.home.pages()).unwrap();
        let mut found: Vec<String> = (kept.iter().filter(|kept| kept.is_edit))
            .map(|kept| fs::read_to_string(&kept.file).unwrap())
            .collect();
        texts(&self.home.pages(), &mut found);
        for edit in &self.ledger.edits {
            let is_found = found.contains(edit) || {
                let file = self.home.dir.path().join("asked");
                fs::write(&file, edit).unwrap();
                let hash = self.home.git(&["hash-object", file.to_str().unwrap()]);
                let all = self.home.git(&["rev-list", "--objects", "HEAD"]);
                all.lines().any(|line| line.starts_with(&hash)) || staged.contains(&hash)
            };
            assert!(is_found, "{at}: {edit:?} is lost");
        }
    }

    /// Whether the files and HEAD are as they were before `does`, or as they
    /// are to be after it; none when they are neither.
    fn is_done(&self, does: &str) -> Option<bool> {
        let of_head = |path: &str| {
            let (is_there, text) = self.home.try_git(&["show", &format!("HEAD:./{path}")]);
            is_there.then(|| format!("{text}\n"))
        };
        let are = |of: &dyn Fn(&str) -> Option<&'static str>| {
            files_of(does).iter().all(|(path, _)| {
                let text = of(path).map(str::to_owned);
                self.now(path) == text && of_head(path) == text
            })
        };
        match (are(&|path| before(path)), are(&|path| after(does, path))) {
            (true, false) => Some(false),
            (false, true) => Some(true),
            _ => None,
        }
    }
}

fn save_as(file: &std::path::Path, text: &str) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

fn save_into(mut file: &File, text: &str) {
    file.set_len(0).unwrap();
    file.rewind().unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

fn texts(folder: &std::path::Path, found: &mut Vec<String>) {
    for entry in fs::read_dir(folder).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() && entry.file_name() != ".git" {
            texts(&path, found);
        } else if path.is_file() {
            found.extend(fs::read_to_string(&path));
        }
    }
}

/// Runs `then` the `nth` time anything comes to `point`, and tells if it did.
fn when_nth(point: &'static str, nth: usize, then: impl FnOnce() + 'static) -> Rc<Cell<bool>> {
    let (mut then, mut count) = (Some(then), 0);
    let came = Rc::new(Cell::new(false));
    let comes = came.clone();
    WATCH.set(Some(Box::new(move |now| {
        if now == point {
            count += 1;
            if count == nth
                && let Some(then) = then.take()
            {
                then();
                comes.set(true);
            }
        }
    })));
    came
}

#[test]
fn each_write_is_one_commit_of_its_own_files() {
    for (does, files) in DOES {
        for sub in ["", "deep/brain"] {
            let desk = Desk::new(sub);
            let brain = desk.home.brain();
            let done = run(&brain, does).unwrap();
            assert_eq!(done.committed.checked.problems, [], "{does}");
            assert_eq!(desk.is_done(does), Some(true), "{does}");
            let names = desk.home.git(&[
                "show",
                "--name-only",
                "--no-renames",
                "--format=",
                "--relative",
            ]);
            let mut expected: Vec<&str> = files.iter().map(|(path, _)| *path).collect();
            expected.sort_unstable();
            assert_eq!(names.lines().collect::<Vec<_>>(), expected, "{does}");
            let mut named = done.committed.files;
            named.sort_unstable();
            assert_eq!(named, expected);
            let status = desk.home.status();
            assert!(
                status.len() == 1 && status[0].ends_with("other.md"),
                "{does}: {status:?}"
            );
            desk.check(does);
            // What was replaced is kept, and is nobody's edit.
            let (kept, stopped) = brain.kept().unwrap();
            let old = files.iter().filter(|(path, _)| before(path).is_some());
            assert_eq!((kept.len(), stopped.len()), (old.count(), 0), "{does}");
            assert!(kept.iter().all(|kept| !kept.is_edit), "{does}");
            let cleared = brain.clear(None).unwrap();
            assert_eq!(cleared.files, kept.len());
            assert!(brain.kept().unwrap().0.is_empty());
        }
    }
}

#[test]
fn killed_at_any_step_a_write_is_finished_or_not_there() {
    std::thread::scope(|all| {
        for (does, _) in DOES {
            for point in POINTS {
                all.spawn(move || {
                    let desk = Desk::new("");
                    if !desk.home.die(point, &format!("write {does}")) {
                        // A new page takes nothing away.
                        assert!(["taken", "kept", "about to be placed"].contains(point));
                        return;
                    }
                    let at = format!("{does} killed at {point}");
                    let said = settle(&desk.home.pages(), patient()).unwrap();
                    let is_begun = !["planned to", "checked", "planned"].contains(point);
                    assert_eq!(desk.is_done(does), Some(is_begun), "{at}: {said:?}");
                    assert_eq!(desk.home.status(), ["MM other.md"], "{at}");
                    desk.check(&at);
                    let left = desk.home.top().join(".git/ahjo-brain/writing");
                    let left = fs::read_dir(left).map_or(0, |found| found.count());
                    assert_eq!(left, 0, "{at}");
                    if !is_begun {
                        run(&desk.home.brain(), does).unwrap();
                        assert_eq!(desk.is_done(does), Some(true), "{at}");
                    }
                });
            }
        }
    });
}

/// Killed, then a page of it is edited, as a file of that name and through one
/// that was open all along. Settled each way there is, all is found again.
#[test]
fn an_edit_after_a_kill_is_never_lost_and_stops_only_its_own_pages() {
    std::thread::scope(|all| {
        for (does, files) in DOES {
            for point in POINTS {
                all.spawn(move || {
                    for (at, (path, _)) in files.iter().enumerate() {
                        let is_open = before(path).is_some() && at % 2 == 0;
                        for how in [Settle::Finish, Settle::Undo, Settle::Keep] {
                            if !edited_after_a_kill(does, point, path, how, is_open) {
                                break;
                            }
                        }
                        if is_open {
                            edited_after_a_kill(does, point, path, Settle::Finish, false);
                        }
                    }
                });
            }
        }
    });
}

/// Whether the write stopped, so that there was something to settle.
fn edited_after_a_kill(
    does: &str,
    point: &str,
    path: &'static str,
    how: Settle,
    is_open: bool,
) -> bool {
    let mut desk = Desk::new("");
    if !desk.home.die(point, &format!("write {does}")) {
        return false;
    }
    let at = format!("{does} at {point}, {path}, {how:?}, open: {is_open}");
    match is_open {
        true => desk.save_open(path, "# Mine\n\nEdited.\n"),
        false => desk.save(path, "# Mine\n\nEdited.\n"),
    }
    settle(&desk.home.pages(), patient()).unwrap_or_else(|error| panic!("{at}: {}", error.message));
    desk.check(&at);

    // Others go on, also after another start.
    let brain = desk.home.brain();
    let (_, stopped) = brain.kept().unwrap();
    let done = brain.write("notes/beside.md", "# Beside\n", "beside", From::Nothing);
    desk.ledger.commits.extend(done.unwrap().committed.commit);
    desk.check(&at);
    let Some(stopped) = stopped.first() else {
        return false;
    };
    assert_eq!(stopped.paths.len(), files_of(does).len(), "{at}");
    for path in &stopped.paths {
        let error = brain.write(path, "# Over\n", "over", From::Anything);
        assert_eq!(error.unwrap_err().code, "write_stopped", "{at}");
        if desk.now(path).is_some() {
            let status = desk.home.status();
            match brain.commit("mine", Some(std::slice::from_ref(path))) {
                Err(error) => assert_eq!(error.code, "write_stopped", "{at}"),
                // It is as committed, so there is nothing to refuse.
                Ok(done) => {
                    let is_changed = status.iter().any(|line| line.ends_with(path.as_str()));
                    assert!(done.commit.is_none() && !is_changed, "{at}: {path}");
                }
            }
        }
    }
    desk.check(&at);

    let done = brain.settle(&stopped.id, how, false).unwrap();
    assert_eq!(done.committed.checked.problems, [], "{at}");
    desk.ledger.commits.extend(done.committed.commit);
    assert!(brain.kept().unwrap().1.is_empty(), "{at}");
    desk.check(&at);
    match how {
        Settle::Finish => assert_eq!(desk.is_done(does), Some(true), "{at}"),
        Settle::Undo => assert_eq!(desk.is_done(does), Some(false), "{at}"),
        // Its page is as it is, or the edit came too late for it and is shown.
        Settle::Keep => {}
    }
    if how != Settle::Keep {
        assert_eq!(desk.home.status(), ["MM other.md"], "{at}");
    }
    true
}

/// One who waits to commit gets the turn after the settling, and finds
/// nothing stopped any more (ahjo-2vw8).
#[test]
fn a_write_is_settled_in_the_turn_that_commits_it() {
    let mut desk = Desk::new("");
    assert!(desk.home.die("journaled", "write over"));
    desk.save(ALONE, "# Mine\n\nEdited.\n");
    let pages = desk.home.pages();
    settle(&pages, patient()).unwrap();
    let brain = desk.home.brain();
    let stopped = brain.kept().unwrap().1.remove(0);

    let waiting = Rc::new(Cell::new(None));
    let waits = waiting.clone();
    when("done", move || {
        let dir = folder(&Repo::of(&pages).unwrap().unwrap());
        let line = dir.clone();
        waits.set(Some(std::thread::spawn(move || {
            let turn = Turn::take(&pages, patient()).unwrap();
            turn.stopped().len()
        })));
        while in_line(&line) < 2 {
            std::thread::yield_now();
        }
    });
    let done = brain.settle(&stopped.id, Settle::Finish, false).unwrap();
    WATCH.set(None);
    assert!(done.committed.commit.is_some());
    let waiting = waiting.take().expect("the settling came to its end");
    assert_eq!(waiting.join().unwrap(), 0, "still listed as stopped");
    assert!(brain.kept().unwrap().1.is_empty());
}

/// The server lives, and somebody saves at every step: as a new file, and into
/// one that was open before.
#[test]
fn an_edit_at_any_step_of_a_write_is_in_the_page_or_shown() {
    std::thread::scope(|all| {
        for (does, files) in DOES {
            for point in POINTS {
                all.spawn(move || {
                    for (path, _) in *files {
                        for nth in 1..=files.len() {
                            for is_open in [false, true] {
                                if is_open && before(path).is_none() {
                                    continue;
                                }
                                let mut desk = Desk::new("");
                                let mine = format!("# Mine\n\n{point} {nth}\n");
                                let brain = desk.home.brain();
                                let (file, text) = (desk.file(path), mine.clone());
                                let opened =
                                    (desk.open.get(path)).map(|it| it.try_clone().unwrap());
                                let came = when_nth(point, nth, move || match opened {
                                    Some(opened) if is_open => save_into(&opened, &text),
                                    _ => save_as(&file, &text),
                                });
                                let done = run(&brain, does);
                                WATCH.set(None);
                                let at = format!("{does}: {path} at {point} {nth}, {is_open}");
                                if let Ok(done) = &done {
                                    desk.ledger.commits.extend(done.committed.commit.clone());
                                }
                                assert_eq!(brain.kept().unwrap().1.len(), 0, "{at}");
                                if came.get() {
                                    desk.ledger.edits.push(mine);
                                }
                                desk.check(&at);
                                // And after a restart nothing more happens.
                                drop(brain);
                                assert_eq!(
                                    settle(&desk.home.pages(), patient()).unwrap(),
                                    None,
                                    "{at}"
                                );
                                desk.check(&at);
                            }
                        }
                    }
                });
            }
        }
    });
}

/// What settling an interrupted write comes to.
const RECOVERING: &[&str] = &[
    "journaled",
    "linked",
    "built",
    "taken",
    "about to be placed",
    "placed",
    "noted",
    "moved",
    "indexed",
    "stopped",
    "released",
    "kept",
];

#[test]
fn recovery_may_be_met_by_edits_and_killed_again() {
    std::thread::scope(|all| {
        for first in ["journaled", "taken", "placed", "noted", "moved"] {
            for second in RECOVERING {
                all.spawn(move || {
                    for path in [KNOTS, GUIDE, HULL, RIG] {
                        let at = format!("{first}, {second}, {path}");
                        let mut desk = Desk::new("");
                        assert!(desk.home.die(first, "write move"), "{at}");
                        // At this step of the first recovery somebody saves.
                        let (file, text) = (desk.file(path), format!("# Mine\n\n{at}\n"));
                        let saved = text.clone();
                        let came = when_nth(second, 1, move || save_as(&file, &saved));
                        let _ = settle(&desk.home.pages(), patient());
                        WATCH.set(None);
                        if came.get() {
                            desk.ledger.edits.push(text);
                        }
                        desk.check(&at);

                        // The same killed there, with an edit before the next.
                        let mut desk = Desk::new("");
                        assert!(desk.home.die(first, "write move"), "{at}");
                        desk.home.die(second, "settle");
                        desk.save(path, "# Mine\n\nBetween.\n");
                        desk.home.die(second, "settle");
                        desk.save_open(HULL, "# Mine\n\nAgain.\n");
                        settle(&desk.home.pages(), patient()).unwrap();
                        desk.check(&at);
                        let brain = desk.home.brain();
                        for stopped in brain.kept().unwrap().1 {
                            brain.settle(&stopped.id, Settle::Undo, false).unwrap();
                        }
                        desk.check(&at);
                        assert!(brain.kept().unwrap().1.is_empty(), "{at}");
                    }
                });
            }
        }
    });
}

/// Killed, and killed again while that is settled; then somebody saves at
/// each step of the second settling, and each step is come to.
#[test]
fn a_second_recovery_may_be_met_by_edits() {
    let met = Mutex::new(BTreeSet::new());
    std::thread::scope(|all| {
        for first in ["journaled", "placed"] {
            for (turn, second) in RECOVERING.iter().enumerate() {
                let met = &met;
                all.spawn(move || {
                    for (number, third) in RECOVERING.iter().enumerate() {
                        let path = [KNOTS, GUIDE, HULL, RIG][(turn + number) % 4];
                        let at = format!("{first}, {second}, {third}, {path}");
                        let mut desk = Desk::new("");
                        assert!(desk.home.die(first, "write move"), "{at}");
                        if !desk.home.die(second, "settle") {
                            // Without an edit nothing stops.
                            assert_eq!(*second, "stopped", "{at}");
                            return;
                        }
                        if *third == "stopped" {
                            desk.save(HULL, "# Mine\n\nBetween.\n");
                        }
                        let (file, text) = (desk.file(path), format!("# Mine\n\n{at}\n"));
                        let (saved, over) = (text.clone(), desk.file(path));
                        let was = Rc::new(Cell::new(None));
                        let seen = was.clone();
                        let came = when_nth(third, 1, move || {
                            seen.set(fs::read_to_string(over).ok());
                            save_as(&file, &saved);
                        });
                        let _ = settle(&desk.home.pages(), patient());
                        WATCH.set(None);
                        if came.get() {
                            desk.typed(was.take(), &text);
                            met.lock().unwrap().insert((*third, path));
                        }
                        desk.check(&at);
                        settle(&desk.home.pages(), patient()).unwrap();
                        desk.check(&at);
                    }
                });
            }
        }
    });
    let met = met.into_inner().unwrap();
    for point in RECOVERING {
        for path in [KNOTS, GUIDE, HULL, RIG] {
            assert!(met.contains(&(*point, path)), "never at {point} in {path}");
        }
    }
}

/// Killed once its file is in place; that is then saved into by one who has it
/// open, and its page is taken away.
#[test]
fn a_save_into_a_placed_file_whose_page_then_goes_is_kept() {
    for (is_replaced, is_killed) in [(false, false), (false, true), (true, false)] {
        let mut desk = Desk::new("");
        assert!(desk.home.die("placed", "write over"));
        let open = File::options().write(true).open(desk.file(ALONE)).unwrap();
        fs::remove_file(desk.file(ALONE)).unwrap();
        if is_replaced {
            fs::write(desk.file(ALONE), after("over", ALONE).unwrap()).unwrap();
        }
        let mine = "# Alone\n\nMine.\n";
        save_into(&open, mine);
        desk.ledger.edits.push(mine.to_owned());
        if is_killed {
            assert!(desk.home.die("edit kept", "settle"));
        }
        settle(&desk.home.pages(), patient()).unwrap();
        desk.check("settled");
        let brain = desk.home.brain();
        let stopped = brain.kept().unwrap().1;
        assert_eq!(stopped.is_empty(), is_replaced);
        for stopped in stopped {
            brain.settle(&stopped.id, Settle::Finish, false).unwrap();
        }
        assert_eq!(desk.is_done("over"), Some(true));
        desk.check("finished");
        // It stays open, and is saved into again.
        let last = "# Alone\n\nLast.\n";
        save_into(&open, last);
        desk.typed(Some(mine.to_owned()), last);
        desk.check("saved again");
    }
}

/// The same, with nothing saved into it until all is over.
#[test]
fn a_placed_file_whose_page_went_is_kept_for_a_late_save() {
    let mut desk = Desk::new("");
    assert!(desk.home.die("placed", "write over"));
    let open = File::options().write(true).open(desk.file(ALONE)).unwrap();
    fs::remove_file(desk.file(ALONE)).unwrap();
    fs::write(desk.file(ALONE), after("over", ALONE).unwrap()).unwrap();
    settle(&desk.home.pages(), patient()).unwrap();
    assert_eq!(desk.is_done("over"), Some(true));
    let late = "# Alone\n\nLate.\n";
    save_into(&open, late);
    desk.ledger.edits.push(late.to_owned());
    desk.check("saved late");
}

#[test]
fn a_link_made_while_a_page_moves_refuses_the_move() {
    let mut desk = Desk::new("");
    let brain = desk.home.brain();
    let file = desk.file("notes/late.md");
    let late = "# Late\n\nSee [[knots]].\n";
    when("planned to", move || save_as(&file, late));
    let done = run(&brain, "move").unwrap();
    WATCH.set(None);
    let problems = &done.committed.checked.problems;
    assert!(
        problems.iter().any(|it| it.text.contains("[[knots]]")),
        "{problems:?}"
    );
    assert_eq!(desk.is_done("move"), Some(false));
    desk.ledger.edits.push(late.to_owned());
    desk.check("refused");
}

/// An editor that has the page open for days saves into it at last.
#[test]
fn a_late_save_is_kept_and_shown_until_the_user_removes_it() {
    let mut desk = Desk::new("");
    let brain = desk.home.brain();
    run(&brain, "over").unwrap();
    run(&brain, "move").unwrap();
    drop(brain);
    desk.home.brain();
    desk.save_open(ALONE, "# Alone\n\nLate.\n");
    desk.save_open(KNOTS, "# Knots\n\nLate.\n");
    desk.home.commit(&["third"]).unwrap();
    let brain = desk.home.brain();
    let edits = || {
        let (kept, _) = brain.kept().unwrap();
        (kept.into_iter().filter(|kept| kept.is_edit))
            .map(|kept| (kept.path, kept.id))
            .collect::<Vec<_>>()
    };
    let found = edits();
    let paths: Vec<&str> = found.iter().map(|(path, _)| path.as_str()).collect();
    assert!(paths.contains(&ALONE) && paths.contains(&KNOTS) && paths.len() == 2);
    // Clearing takes the others alone.
    assert_eq!(brain.clear(None).unwrap().files, 2);
    desk.check("cleared");
    assert_eq!(edits(), found);

    // Saved into again, it is no longer the edit that was shown.
    let of = |path: &str, all: &[(String, String)]| {
        all.iter()
            .find(|(known, _)| known == path)
            .unwrap()
            .1
            .clone()
    };
    let shown = of(ALONE, &found);
    desk.save_open(ALONE, "# Alone\n\nLater.\n");
    desk.ledger.edits.retain(|edit| !edit.contains("Late."));
    assert_eq!(brain.clear(Some(&shown)).unwrap_err().code, "unknown_edit");
    desk.check("saved again");

    // Nor is it removed when it is saved into while it is on its way out.
    let shown = of(ALONE, &edits());
    let opened = desk.open[ALONE].try_clone().unwrap();
    when("aside", move || save_into(&opened, "# Alone\n\nLast.\n"));
    let cleared = brain.clear(Some(&shown)).unwrap();
    WATCH.set(None);
    assert_eq!((cleared.files, cleared.stayed), (0, vec![ALONE.to_owned()]));
    desk.ledger.edits.retain(|edit| !edit.contains("Later."));
    desk.ledger.edits.push("# Alone\n\nLast.\n".into());
    desk.check("saved while it went");
    for (_, id) in edits() {
        assert_eq!(brain.clear(Some(&id)).unwrap().files, 1);
    }
    assert!(brain.kept().unwrap().0.is_empty());
}

#[test]
fn killed_while_it_clears_every_edit_is_still_shown() {
    let mut desk = Desk::new("");
    run(&desk.home.brain(), "over").unwrap();
    assert!(desk.home.die("aside", "write clear"));
    desk.save_open(ALONE, "# Alone\n\nLate.\n");
    desk.check("killed while clearing");
    let brain = desk.home.brain();
    assert_eq!(brain.clear(None).unwrap().files, 0);
    desk.check("cleared again");
    let edit = brain.kept().unwrap().0.remove(0);
    assert_eq!(brain.clear(Some(&edit.id)).unwrap().files, 1);
}

#[test]
fn what_is_in_the_way_refuses_a_write_and_nothing_changes() {
    let refused = |desk: &Desk, does: &str, code: &str, names: &str| {
        let (head, status) = (desk.home.git(&["rev-parse", "HEAD"]), desk.home.status());
        let files: Vec<_> = files_of(does)
            .iter()
            .map(|(path, _)| desk.now(path))
            .collect();
        let error = run(&desk.home.brain(), does).unwrap_err();
        assert_eq!(error.code, code, "{}", error.message);
        assert!(error.message.contains(names), "{}", error.message);
        assert_eq!(desk.home.git(&["rev-parse", "HEAD"]), head);
        assert_eq!(desk.home.status(), status);
        let now: Vec<_> = files_of(does)
            .iter()
            .map(|(path, _)| desk.now(path))
            .collect();
        assert_eq!(now, files);
        desk.check(does);
    };
    // Somebody's edit, in any file the write is about.
    for (does, path) in [
        ("over", ALONE),
        ("delete", ALONE),
        ("move", KNOTS),
        ("move", RIG),
    ] {
        let mut desk = Desk::new("");
        desk.save(path, &format!("{}\nMine.\n", text_of(path)));
        refused(&desk, does, "page_edited", path);
        // Staged, with the file as it was.
        desk.home.git(&["add", path]);
        desk.ledger
            .staged
            .push(desk.home.git(&["ls-files", "--stage", path]));
        fs::write(desk.file(path), text_of(path)).unwrap();
        refused(&desk, does, "page_edited", path);
    }
    // A file in the new page's place, and one that is only staged there.
    for (does, path, code) in [
        ("new", FRESH, "page_edited"),
        ("move", GUIDE, "page_exists"),
    ] {
        let mut desk = Desk::new("");
        desk.save(path, "# Theirs\n");
        refused(&desk, does, code, path);
        desk.home.git(&["add", path]);
        desk.ledger
            .staged
            .push(desk.home.git(&["ls-files", "--stage", path]));
        fs::remove_file(desk.file(path)).unwrap();
        refused(&desk, does, "page_edited", path);
        fs::write(desk.file(path), "# Theirs\n").unwrap();
        desk.home.git(&["commit", "-q", "-m", "theirs", "--", path]);
        desk.ledger.staged.pop();
        refused(&desk, does, "page_exists", path);
    }
    // A folder that leads out of the brain.
    #[cfg(unix)]
    {
        let desk = Desk::new("");
        let outside = desk.home.dir.path().join("outside");
        fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, desk.file("notes/made")).unwrap();
        let error = run(&desk.home.brain(), "new").unwrap_err();
        assert_eq!(error.code, "bad_request");
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    }
}

#[test]
fn of_two_writers_from_one_version_the_second_is_told_the_newer() {
    let desk = Desk::new("");
    let brain = desk.home.brain();
    let read = brain.show("alone").unwrap().version;
    let write = |text: &str| brain.write(ALONE, text, "mine", From::Version(&read));
    let first = write("# Alone\n\nFirst.\n").unwrap().version.unwrap();
    let error = write("# Alone\n\nSecond.\n").unwrap_err();
    assert_eq!(error.code, "page_changed");
    assert!(error.message.contains(&first), "{}", error.message);
    assert_eq!(brain.show("alone").unwrap().version, first);
    // The first again is done already, whatever it was made from.
    let again = write("# Alone\n\nFirst.\n").unwrap();
    assert_eq!((again.committed.commit, again.version), (None, Some(first)));

    // Many at once from one version: one of them is written.
    let read = brain.show("alone").unwrap().version;
    let wrote: Vec<bool> = std::thread::scope(|all| {
        let each: Vec<_> = (0..8)
            .map(|at| {
                let (brain, read) = (&brain, &read);
                let text = format!("# Alone\n\nBy {at}.\n");
                all.spawn(move || {
                    brain
                        .write(ALONE, &text, "mine", From::Version(read))
                        .is_ok()
                })
            })
            .collect();
        each.into_iter().map(|each| each.join().unwrap()).collect()
    });
    assert_eq!(wrote.iter().filter(|wrote| **wrote).count(), 1);
}

/// Where whoever asks may not read, what holds up a commit is waited for before
/// a page is looked at, so that the wait does not tell that the page has the
/// old text (ahjo-vvs8). One who may read hears at once that it has not.
#[test]
fn a_blind_edit_waits_for_git_before_it_looks_at_the_page() {
    let points = |held: &str, old: &str, is_blind: bool| {
        let desk = Desk::new("");
        let brain = desk.home.brain();
        let held = desk.home.top().join(".git").join(held);
        fs::write(&held, desk.home.git(&["rev-parse", "HEAD"])).unwrap();
        let points = Rc::new(RefCell::new(Vec::new()));
        let came = points.clone();
        WATCH.set(Some(Box::new(move |now| {
            if now == "held up" {
                fs::remove_file(&held).unwrap();
            }
            if ["held up", "planned to"].contains(&now) {
                came.borrow_mut().push(now.to_owned());
            }
        })));
        let message = Message {
            is_blind,
            ..Message::from("a write")
        };
        let done = brain.edit("alone", &[(old.into(), "# Other".into())], message);
        WATCH.set(None);
        (points.take(), done.map_err(|error| error.code))
    };
    for held in [
        "MERGE_HEAD",
        "index.lock",
        "HEAD.lock",
        "refs/heads/main.lock",
    ] {
        let (came, done) = points(held, "# Alone", true);
        assert_eq!(came, ["held up", "planned to"], "{held}");
        assert!(done.unwrap().committed.commit.is_some(), "{held}");
        for (is_blind, order) in [
            (true, &["held up", "planned to"][..]),
            (false, &["planned to"]),
        ] {
            let (came, done) = points(held, "no such words", is_blind);
            assert_eq!(came, order, "{held}, {is_blind}");
            assert_eq!(done.unwrap_err(), "edit_unclear", "{held}, {is_blind}");
        }
    }
}

/// Whatever refuses a blind edit, the same is done first (ahjo-vvs8).
#[test]
fn a_blind_edit_is_checked_whether_its_old_text_is_there_or_not() {
    let desk = Desk::new("");
    let brain = desk.home.brain();
    let points = |edits: &[(&str, &str)], is_blind: bool| {
        let points = Rc::new(RefCell::new(Vec::new()));
        let came = points.clone();
        WATCH.set(Some(Box::new(move |now| {
            came.borrow_mut().push(now.to_owned());
        })));
        let message = Message {
            is_blind,
            ..Message::from("a write")
        };
        let edits: Vec<_> = (edits.iter())
            .map(|(old, new)| ((*old).to_owned(), (*new).to_owned()))
            .collect();
        let done = brain.edit("alone", &edits, message);
        WATCH.set(None);
        assert!(done.is_err() || done.unwrap().committed.commit.is_none());
        points.take()
    };
    for (edits, sighted) in [
        (&[("no such words", "x")][..], &["planned to"][..]),
        (
            &[("# Alone", "x y z"), ("no such words", "x")],
            &["planned to"],
        ),
        (
            &[("# Alone", "x y z"), ("x y z", "# Alone")],
            &["planned to"],
        ),
        (&[("# Alone", "[[nowhere]]")], &["planned to", "checked"]),
    ] {
        assert_eq!(points(edits, true), ["planned to", "checked"], "{edits:?}");
        assert_eq!(points(edits, false), sighted, "{edits:?}");
    }
}
