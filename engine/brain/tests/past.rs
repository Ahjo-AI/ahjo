//! What Git remembers of a brain as a whole.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use ahjo_brain_engine::{Brain, Day, Filed, Places};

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

    fn git(&self, args: &[&str], day: i64) {
        // 2031-02-01T12:00:00Z is day 1.
        let time = format!("{} +0000", 1_927_713_600 + (day - 1) * 86_400);
        let done = Command::new("git")
            .arg("-C")
            .arg(self.0.path().join("repo"))
            .args(["-c", "user.name=Robin"])
            .args(["-c", "user.email=robin@example.invalid"])
            .args(args)
            .env("GIT_AUTHOR_DATE", &time)
            .env("GIT_COMMITTER_DATE", &time)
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
    }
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
