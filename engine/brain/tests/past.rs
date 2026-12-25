//! What Git remembers of a brain as a whole.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use ahjo_brain_engine::{Brain, Day, Days, Filed, Places, Span};

/// A brain in the folder `pages` of a repository with other files in it.
struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Home {
        let home = Home(tempfile::tempdir().unwrap());
        fs::create_dir_all(home.pages()).unwrap();
        home.git(&["init", "-q", "-b", "main"], 0);
        home
    }

    fn pages(&self) -> PathBuf {
        self.0.path().join("repo/pages")
    }

    fn open(&self) -> Brain {
        Brain::open(&Places {
            pages: self.pages(),
            sources: self.0.path().join("sources"),
            index: self.0.path().join("index"),
            model: None,
            policy: String::new(),
        })
        .unwrap()
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.pages().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    fn remove(&self, path: &str) {
        fs::remove_file(self.pages().join(path)).unwrap();
    }

    fn rename(&self, from: &str, to: &str) {
        let to = self.pages().join(to);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::rename(self.pages().join(from), to).unwrap();
    }

    /// Commits all there is, as if on `day` of February 2031.
    fn commit(&self, day: i64) {
        self.git(&["add", "-A"], day);
        self.git(&["commit", "-q", "-m", "work"], day);
    }

    /// Commits all there is as if at `time`, such as 2031-03-30T01:30:00Z.
    fn commit_at(&self, time: &str, message: &str) {
        self.git_at(&["add", "-A"], time);
        self.git_at(&["commit", "-q", "-m", message], time);
    }

    fn git(&self, args: &[&str], day: i64) {
        // 2031-02-01T12:00:00Z is day 1.
        let time = 1_927_713_600 + (day - 1) * 86_400;
        self.git_at(args, &format!("{time} +0000"));
    }

    fn git_at(&self, args: &[&str], time: &str) {
        let done = Command::new("git")
            .arg("-C")
            .arg(self.0.path().join("repo"))
            .args(["-c", "user.name=Robin"])
            .args(["-c", "user.email=robin@example.invalid"])
            .args(args)
            .env("GIT_AUTHOR_DATE", time)
            .env("GIT_COMMITTER_DATE", time)
            .env("GIT_CONFIG_GLOBAL", self.0.path().join("none"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&done.stderr).into_owned();
        assert!(done.status.success(), "git {args:?}: {said}");
    }
}

fn day(day: &str, pages: &[&str]) -> Day {
    Day {
        day: day.to_owned(),
        pages: pages.iter().map(|page| (*page).to_owned()).collect(),
        gone: Vec::new(),
    }
}

/// From one day to another, as Helsinki has them.
fn days<'a>(from: &'a str, to: &'a str) -> Days<'a> {
    Days {
        from: Some(from),
        to: Some(to),
        zone: "Europe/Helsinki",
    }
}

/// Each page of a span: its path, where it was at the two ends, and how many
/// commits touched it.
fn ends(span: &Span) -> Vec<(&str, Option<&str>, Option<&str>, usize)> {
    (span.pages.iter())
        .map(|page| {
            let path = |then: &'_ Option<ahjo_brain_engine::Then>| {
                then.as_ref().map(|then| then.path.clone())
            };
            let own = |path: Option<String>| {
                path.map(|path| match path == page.path {
                    true => "there",
                    false => "elsewhere",
                })
            };
            (
                page.path.as_str(),
                own(path(&page.before)),
                own(path(&page.after)),
                page.commits.len(),
            )
        })
        .collect()
}

#[test]
fn days_tell_what_was_worked_on_under_the_names_pages_have_now() {
    let home = Home::new();
    assert_eq!(home.open().worked().unwrap().days, []);

    home.write("boats/keel.md", "# Keel\n\nIt is the spine of a boat.\n");
    home.write("boats/mast.md", "# Mast\n\nIt holds the sail up.\n");
    fs::write(home.pages().join("../other.md"), "Not of the brain.\n").unwrap();
    home.commit(1);
    home.write("boats/mast.md", "# Mast\n\nIt holds both sails up.\n");
    home.commit(2);
    home.write("boats/mast.md", "# Mast\n\nIt holds all the sails up.\n");
    home.commit(2);
    home.rename("boats/keel.md", "parts/spine of it.md");
    home.commit(4);
    home.remove("boats/mast.md");
    home.commit(5);

    let worked = home.open().worked().unwrap();
    assert_eq!(worked.reordered, 0);
    assert_eq!(
        worked.days,
        [
            day("2031-02-01", &["boats/mast.md", "parts/spine of it.md"]),
            day("2031-02-02", &["boats/mast.md"]),
            day("2031-02-04", &["parts/spine of it.md"]),
        ]
    );
}

#[test]
fn a_commit_that_reorders_the_brain_is_no_days_work_but_moves_are_followed() {
    let home = Home::new();
    for at in 0..301 {
        home.write(&format!("old/{at}.md"), &format!("# Page {at}\n"));
    }
    home.commit(1);
    home.write("old/7.md", "# Page 7\n\nWith a word.\n");
    home.commit(2);
    fs::rename(home.pages().join("old"), home.pages().join("new")).unwrap();
    home.commit(3);

    let worked = home.open().worked().unwrap();
    assert_eq!(worked.reordered, 2);
    assert_eq!(worked.days, [day("2031-02-02", &["new/7.md"])]);
}

#[test]
fn filed_pages_say_where_they_went() {
    let home = Home::new();
    let filed = |path: &str, title: &str, day: &str, to: &[&str], is_moved| Filed {
        path: path.to_owned(),
        title: title.to_owned(),
        origin: "scanner".to_owned(),
        time: format!("{day}T12:00:00Z"),
        to: to.iter().map(|page| (*page).to_owned()).collect(),
        is_moved,
    };
    let note = |title: &str| {
        format!("---\nkind: note\norigin: scanner\n---\n# {title}\n\nOf {title}, at length.\n")
    };
    home.write("boats/sail.md", "# Sail\n");
    home.write("boats/hull.md", "# Hull\n");
    for title in ["Moved", "Folded", "Dropped", "Waits", "Shifted"] {
        home.write(&format!("in/{title}.md"), &note(title));
    }
    home.commit(1);
    assert_eq!(home.open().filed().unwrap(), [], "a brain with no inbox");

    home.write("brain.toml", "inbox = \"in\"\nignore = [\"boats/maps\"]\n");
    home.commit(2);
    assert_eq!(home.open().filed().unwrap(), []);
    home.rename("in/Moved.md", "boats/moved.md");
    home.commit(3);
    home.remove("in/Folded.md");
    home.write("boats/sail.md", "# Sail\n\nIt folds.\n");
    home.write("boats/maps/all.md", "# All of it\n");
    home.write("in/Waits.md", &note("Waits and says more"));
    home.commit(4);
    home.remove("in/Dropped.md");
    home.commit(5);
    home.rename("in/Shifted.md", "in/later/Shifted.md");
    home.commit(6);

    assert_eq!(
        home.open().filed().unwrap(),
        [
            filed("in/Dropped.md", "Dropped", "2031-02-05", &[], false),
            filed(
                "in/Folded.md",
                "Folded",
                "2031-02-04",
                &["boats/sail.md"],
                false
            ),
            filed(
                "in/Moved.md",
                "Moved",
                "2031-02-03",
                &["boats/moved.md"],
                true
            ),
        ]
    );
}

#[test]
fn the_last_commits_name_the_pages_that_are_there_now() {
    let home = Home::new();
    home.write("boats/keel.md", "# Keel\n");
    home.write("boats/mast.md", "# Mast\n");
    home.commit(1);
    home.write("boats/mast.md", "# Mast\n\nTaller.\n");
    home.remove("boats/keel.md");
    home.commit(2);
    let brain = home.open();
    let recent = brain.recent(5).unwrap();
    let told: Vec<(&str, &str, Vec<&str>)> = (recent.iter())
        .map(|commit| {
            let pages = commit.pages.iter().map(|page| page.title.as_str());
            (&commit.time[..10], commit.author.as_str(), pages.collect())
        })
        .collect();
    assert_eq!(
        told,
        [
            ("2031-02-02", "Robin", vec!["Mast"]),
            ("2031-02-01", "Robin", vec!["Mast"]),
        ]
    );
    assert_eq!(recent[0].message, "work");
    assert_eq!(brain.recent(1).unwrap().len(), 1);
}

#[test]
fn a_span_has_the_pages_as_they_were_at_its_two_ends() {
    let home = Home::new();
    let brain = home.open();
    assert!(
        brain
            .span(days("2031-02-02", "2031-02-04"), None)
            .unwrap()
            .pages
            .is_empty()
    );
    let long = "It is the spine of a boat, and is laid down before all else.\n";
    home.write("boats/keel.md", &format!("# Keel\n\n{long}"));
    home.write("boats/mast.md", "# Mast\n\nOne.\n");
    home.write("boats/oar.md", "---\norigin: desk\n---\n# Oar\n\nAsh.\n");
    home.write("boats/still.md", "# Still\n");
    home.commit(1);
    home.write("boats/mast.md", "# Mast\n\nTwo.\n");
    home.commit(2);
    home.write("boats/mast.md", "# Mast\n\nThree.\n");
    home.write("boats/sail.md", "# Sail\n\nIt is of silk.\n");
    home.write("boats/brief.md", "# Brief\n");
    home.rename("boats/keel.md", "parts/keel.md");
    home.commit(3);
    home.write("boats/sail.md", "# Sail\n\nIt is of flax.\n");
    home.remove("boats/oar.md");
    home.remove("boats/brief.md");
    home.commit(4);
    // After the span: it changes nothing in it but what a page is called.
    home.write("boats/mast.md", "# Mast\n\nFour.\n");
    home.rename("boats/sail.md", "parts/sail.md");
    home.commit(5);

    let span = brain.span(days("2031-02-02", "2031-02-04"), None).unwrap();
    let (here, elsewhere) = (Some("there"), Some("elsewhere"));
    assert_eq!(
        ends(&span),
        [
            ("boats/brief.md", None, None, 2),
            ("boats/mast.md", here, here, 2),
            ("boats/oar.md", here, None, 1),
            ("parts/keel.md", elsewhere, here, 1),
            ("parts/sail.md", None, elsewhere, 2),
        ]
    );
    let mast = &span.pages[1];
    let text = |then: &Option<ahjo_brain_engine::Then>| then.as_ref().unwrap().text.clone();
    assert_eq!(text(&mast.before), "# Mast\n\nOne.\n");
    assert_eq!(text(&mast.after), "# Mast\n\nThree.\n");
    let oar = span.pages[2].before.as_ref().unwrap();
    assert_eq!((oar.origin.as_str(), oar.title.as_str()), ("desk", "Oar"));
    let told: Vec<&str> = span.commits.iter().map(|it| it.day.as_str()).collect();
    assert_eq!(told, ["2031-02-04", "2031-02-03", "2031-02-02"]);

    // What was said and corrected within it is found by its commits.
    let sail = &span.pages[4];
    let was = brain.version("parts/sail.md", &sail.commits[1]).unwrap().1;
    assert_eq!(was, "# Sail\n\nIt is of silk.\n");
    assert_eq!(text(&sail.after), "# Sail\n\nIt is of flax.\n");

    // One page alone, by its name, or its path once it is deleted.
    for (name, path) in [
        ("Mast", "boats/mast.md"),
        ("boats/oar.md", "boats/oar.md"),
        ("keel", "parts/keel.md"),
    ] {
        let span = brain
            .span(days("2031-02-02", "2031-02-04"), Some(name))
            .unwrap();
        let pages: Vec<&str> = span.pages.iter().map(|page| page.path.as_str()).collect();
        assert_eq!(pages, [path]);
        assert_eq!(span.commits.len(), span.pages[0].commits.len());
    }
    let still = brain
        .span(days("2031-02-02", "2031-02-04"), Some("still"))
        .unwrap();
    assert!(still.pages.is_empty() && still.commits.is_empty());
    let unknown = brain.span(days("2031-02-02", "2031-02-04"), Some("rudder"));
    assert_eq!(unknown.unwrap_err().code, "unknown_page");
}

/// Summer time begins there on 2031-03-30 at 03:00, and ends on 2031-10-26
/// at 04:00.
#[test]
fn a_day_is_the_users_own_also_when_summer_time_begins_or_ends() {
    let home = Home::new();
    for (at, time) in [
        // 23:59 and 01:00 in winter, two hours before UTC.
        "2031-03-28T21:59:00Z",
        "2031-03-28T23:00:00Z",
        // 23:30 and 00:30 around the day that has 23 hours.
        "2031-03-30T20:30:00Z",
        "2031-03-30T21:30:00Z",
        // 00:30 and 23:30 on the day that has 25.
        "2031-10-25T21:30:00Z",
        "2031-10-26T21:30:00Z",
        "2031-10-26T22:00:00Z",
    ]
    .iter()
    .enumerate()
    {
        home.write(&format!("p{at}.md"), &format!("# Page {at}\n"));
        home.commit_at(time, "work");
    }
    let brain = home.open();
    for (day, pages) in [
        ("2031-03-28", &["p0.md"][..]),
        ("2031-03-29", &["p1.md"]),
        ("2031-03-30", &["p2.md"]),
        ("2031-03-31", &["p3.md"]),
        ("2031-10-25", &[]),
        ("2031-10-26", &["p4.md", "p5.md"]),
        ("2031-10-27", &["p6.md"]),
    ] {
        let (zone, worked) = brain.worked_in(days(day, day)).unwrap();
        assert_eq!(zone, "Europe/Helsinki");
        assert_eq!(worked.days, [self::day(day, pages)]);
        let span = brain.span(days(day, day), None).unwrap();
        let listed: Vec<&str> = span.pages.iter().map(|page| page.path.as_str()).collect();
        assert_eq!(listed, pages, "{day}");
    }
    // Every day is there, once, over the change of time.
    let (_, worked) = brain.worked_in(days("2031-03-28", "2031-04-02")).unwrap();
    let told: Vec<(&str, usize)> = (worked.days.iter())
        .map(|day| (day.day.as_str(), day.pages.len()))
        .collect();
    assert_eq!(
        told,
        [
            ("2031-03-28", 1),
            ("2031-03-29", 1),
            ("2031-03-30", 1),
            ("2031-03-31", 1),
            ("2031-04-01", 0),
            ("2031-04-02", 0),
        ]
    );
}

/// Every one of `days` has as many pages, by the same paths, as the list of
/// that day alone.
#[track_caller]
fn each_day_lists_its_pages(brain: &Brain, days_of: &[Day]) {
    for day in days_of {
        let mut told: Vec<&String> = day.pages.iter().chain(&day.gone).collect();
        told.sort_unstable();
        let span = brain.span(days(&day.day, &day.day), None).unwrap();
        let listed: Vec<&String> = span.pages.iter().map(|page| &page.path).collect();
        assert_eq!(told, listed, "{}", day.day);
    }
}

#[test]
fn two_pages_that_had_one_path_are_two_on_their_days_and_in_the_list() {
    let home = Home::new();
    home.write("old.md", "# Old\n\nThe first to stand here, long ago.\n");
    home.write("new.md", "# New\n\nIt was written somewhere else.\n");
    home.commit(1);
    home.write("old.md", "# Old\n\nThe first to stand here, and mended.\n");
    home.write("new.md", "# New\n\nIt was written elsewhere, and mended.\n");
    home.commit(2);
    home.remove("old.md");
    home.commit(3);
    home.rename("new.md", "old.md");
    home.commit(4);
    let brain = home.open();
    let asked = days("2031-02-01", "2031-02-04");
    let (_, worked) = brain.worked_in(asked).unwrap();
    assert_eq!(worked.days[1].pages, ["old.md", "old.md"]);
    assert_eq!(brain.span(asked, None).unwrap().pages.len(), 2);
    each_day_lists_its_pages(&brain, &worked.days);
}

#[test]
fn what_is_done_beside_the_brain_or_thrown_away_is_no_part_of_a_span() {
    let home = Home::new();
    let beside = home.0.path().join("repo/beside.txt");
    fs::write(&beside, "one\n").unwrap();
    home.commit(1);
    home.write("keel.md", "# Keel\n\nIt is laid.\n");
    home.commit(2);
    home.git(&["switch", "-q", "-c", "other"], 2);
    home.write("keel.md", "# Keel\n\nIt is thrown away.\n");
    home.commit(3);
    home.git(&["switch", "-q", "main"], 3);
    fs::write(&beside, "two\n").unwrap();
    home.commit(4);
    let merge = ["merge", "-q", "-s", "ours", "-m", "Keep ours", "other"];
    home.git(&merge, 5);
    let asked = Days {
        from: None,
        to: Some("2031-02-05"),
        zone: "UTC",
    };
    let brain = home.open();
    let span = brain.span(asked, None).unwrap();
    assert_eq!((span.from.as_str(), span.commits.len()), ("2031-02-02", 1));
    let after = span.pages[0].after.as_ref().unwrap();
    assert!(after.text.ends_with("It is laid.\n"));
    let (_, worked) = brain.worked_in(asked).unwrap();
    let told: Vec<usize> = worked.days.iter().map(|day| day.pages.len()).collect();
    assert_eq!(told, [1, 0, 0, 0]);
}

/// More commits than one Git is asked for.
#[test]
fn a_long_history_is_told_whole_and_in_its_order() {
    let home = Home::new();
    for at in 0..230 {
        home.write("log.md", &format!("# Log\n\nEntry {at}.\n"));
        home.commit_at("2031-02-02T12:00:00Z", &format!("entry {at}"));
    }
    let asked = days("2031-02-02", "2031-02-02");
    let span = home.open().span(asked, None).unwrap();
    let told: Vec<&str> = span.commits.iter().map(|it| it.message.as_str()).collect();
    let made: Vec<String> = (0..230).rev().map(|at| format!("entry {at}")).collect();
    assert_eq!(told, made);
    let page = &span.pages[0];
    assert!(page.before.is_none() && page.commits.len() == 230);
    assert!(page.after.as_ref().unwrap().text.ends_with("Entry 229.\n"));
}

#[test]
fn the_days_of_a_span_have_the_pages_that_it_lists() {
    let home = Home::new();
    for at in 0..301 {
        home.write(
            &format!("old/{at}.md"),
            &format!("# Page {at}\n\nOf {at}.\n"),
        );
    }
    home.commit(1);
    home.write("old/7.md", "# Page 7\n\nOf 7 and more.\n");
    home.write("old/8.md", "# Page 8\n\nOf 8 and more.\n");
    home.write("old/note.txt", "No page.\n");
    home.commit(2);
    fs::rename(home.pages().join("old"), home.pages().join("new")).unwrap();
    home.commit(3);
    home.remove("new/8.md");
    home.remove("new/9.md");
    home.commit(4);
    // One goes, and another comes to its place: each keeps its own.
    home.rename("new/7.md", "new/other.md");
    home.commit(5);
    home.write("new/7.md", "# Another\n\nIt came to an empty place.\n");
    home.commit(6);

    let brain = home.open();
    let asked = days("2031-02-01", "2031-02-07");
    let (_, worked) = brain.worked_in(asked).unwrap();
    let span = brain.span(asked, None).unwrap();
    assert_eq!((worked.reordered, span.reordered), (2, 2));
    let mut listed: Vec<&str> = span.pages.iter().map(|page| page.path.as_str()).collect();
    listed.sort_unstable();
    assert_eq!(listed, ["new/7.md", "new/8.md", "new/9.md", "new/other.md"]);
    let gone: Vec<&[String]> = worked.days.iter().map(|day| &day.gone[..]).collect();
    assert_eq!(gone[3], ["new/8.md", "new/9.md"]);
    assert_eq!(worked.days[1].pages, ["new/8.md", "new/other.md"]);
    each_day_lists_its_pages(&brain, &worked.days);
    // The days without a span leave out the same commits.
    assert_eq!(brain.worked().unwrap().reordered, 2);

    // With no first day it is the brain's, and no last day is today.
    let open = Days {
        from: None,
        to: Some("2031-02-02"),
        zone: "UTC",
    };
    assert_eq!(brain.worked_in(open).unwrap().1.days.len(), 2);
}

#[test]
fn a_span_that_is_none_is_refused() {
    let home = Home::new();
    let brain = home.open();
    for (from, to, zone, why) in [
        ("2031-02-03", "2031-02-02", "UTC", "before it begins"),
        ("2031-02-30", "2031-03-02", "UTC", "2031-02-30 is no day"),
        ("2031-02-01", "2031-02-02", "Mars/Olympus", "no time zone"),
        ("1031-02-01", "2031-02-02", "UTC", "at most"),
    ] {
        let asked = Days {
            from: Some(from),
            to: Some(to),
            zone,
        };
        let error = brain.span(asked, None).unwrap_err();
        assert_eq!(error.code, "bad_request");
        assert!(error.message.contains(why), "{}", error.message);
        assert_eq!(brain.worked_in(asked).unwrap_err().code, "bad_request");
    }
}

#[test]
fn a_commits_co_authors_are_told_without_their_addresses() {
    let home = Home::new();
    home.write("boats/keel.md", "# Keel\n");
    home.commit_at(
        "2031-02-02T12:00:00Z",
        "Lay it\n\nCo-Authored-By: Pine 3 <pine@example.invalid>\n\
         Co-authored-by: Birch <birch@example.invalid>",
    );
    home.write("boats/keel.md", "# Keel\n\nLaid.\n");
    home.commit(3);
    let span = home
        .open()
        .span(days("2031-02-01", "2031-02-03"), None)
        .unwrap();
    let who: Vec<&[String]> = span.commits.iter().map(|it| &it.co_authors[..]).collect();
    assert_eq!(who[0], [""; 0]);
    assert_eq!(who[1], ["Pine 3", "Birch"]);
    assert_eq!(span.commits[1].message, "Lay it");
}

#[test]
fn a_page_moved_to_where_a_deleted_one_was_is_another_page() {
    let home = Home::new();
    home.write("old.md", "# Old\n\nThe first to stand here, long ago.\n");
    home.write(
        "new.md",
        "# New\n\nIt was written somewhere else entirely.\n",
    );
    home.commit(1);
    home.remove("old.md");
    home.commit(2);
    home.rename("new.md", "old.md");
    home.commit(3);
    home.write("old.md", "# New\n\nIt was changed where it is now.\n");
    home.commit(4);
    let brain = home.open();
    let span = brain.span(days("2031-02-02", "2031-02-04"), None).unwrap();
    assert_eq!(
        ends(&span),
        [
            ("old.md", Some("elsewhere"), Some("there"), 2),
            ("old.md", Some("there"), None, 1),
        ]
    );
}

#[test]
fn a_page_was_last_changed_on_the_day_of_its_last_commit() {
    let home = Home::new();
    home.write("keel.md", "# Keel\n");
    home.write("hull.md", "# Hull\n");
    home.commit(1);
    home.write("keel.md", "# Keel\n\nLaid.\n");
    home.commit(3);
    home.write("mast.md", "# Mast\n");
    let brain = home.open();
    let days = || {
        let days = brain
            .changed_on(&["keel.md", "hull.md", "mast.md"])
            .unwrap();
        days.into_iter()
            .map(Option::unwrap_or_default)
            .collect::<Vec<_>>()
    };
    assert_eq!(days(), ["2031-02-03", "2031-02-01", ""]);
    // What was committed since is read too.
    home.commit(4);
    assert_eq!(days(), ["2031-02-03", "2031-02-01", "2031-02-04"]);
    // One that changed a great many at once says nothing of any of them, but
    // for those it made.
    home.write("hull.md", "# Hull\n\nOf oak.\n");
    for at in 0..300 {
        home.write(&format!("many/{at}.md"), "# One\n");
    }
    home.commit(5);
    assert_eq!(days(), ["2031-02-03", "2031-02-01", "2031-02-04"]);
    let made = brain.changed_on(&["many/7.md"]).unwrap();
    assert_eq!(made, [Some("2031-02-05".to_owned())]);
    // A commit taken back counts no more.
    home.git(&["reset", "-q", "--hard", "HEAD~2"], 6);
    assert_eq!(days(), ["2031-02-03", "2031-02-01", ""]);
}
