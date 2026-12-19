//! A brain that followed many changes answers as one opened from nothing.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

use ahjo_brain_engine::{Brain, Checked, Direction, Places, Search};

/// Numbers that are the same in every run.
struct Dice(u64);

impl Dice {
    fn below(&mut self, most: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 33).unwrap() % most
    }

    fn one<'a, T: ?Sized>(&mut self, of: &[&'a T]) -> &'a T {
        of[self.below(of.len())]
    }
}

const NAMES: &[&str] = &[
    "keel", "Keel", "mast", "sail", "hull", "crew", "README", "raft", "oar", "rope",
];
const FOLDERS: &[&str] = &[
    "notes",
    "notes/deep",
    "notes/deep/er",
    "notes/maps",
    "topics/boats",
    "topics/keel",
    "projects/raft",
    "projects/raft/docs",
    "inbox",
    "expired/notes",
    "expired/topics/boats",
    "elsewhere",
    "notes/.hidden",
];
const ALIASES: &[&str] = &["The Keel", "spine", "KEEL", "canvas", "mast", "team"];
const POLICIES: &[&str] = &[
    "",
    "summaries = true\nignore = [\"notes/maps\"]\ninbox = \"inbox\"\n\
     [collections.notes]\n[collections.inbox]\nloose = true\n\
     [collections.topics]\nentry = \"topic\"\n\
     [collections.projects]\nonly = \"project-{folder}.md\"\n",
    "inbox = \"notes/deep\"\nentities = [\"person\"]\n[kinds.note]\nsource = true\n\
     [kinds.topic]\n[kinds.log]\nrecord = true\n",
    "summaries = 3\n",
];

fn page(dice: &mut Dice) -> String {
    let mut text = String::from("---\n");
    let kind = dice.one(&["note", "topic", "log", ""]);
    writeln!(text, "kind: {kind}").unwrap();
    if dice.below(2) == 0 {
        writeln!(text, "aliases: [\"{}\"]", dice.one(ALIASES)).unwrap();
    }
    if dice.below(3) == 0 {
        writeln!(text, "entity: {}", dice.one(&["person", "place"])).unwrap();
    }
    for relation in ["about", "supersedes", "same_as", "supports"] {
        if dice.below(4) == 0 {
            let target = dice.one(NAMES);
            writeln!(text, "{relation}: [\"[[{target}]]\"]").unwrap();
        }
    }
    if dice.below(4) == 0 {
        text.push_str("expires: 2001-01-01\nsummary: \"It was.\"\n");
    }
    write!(text, "---\n# {}\n\n", dice.one(ALIASES)).unwrap();
    for _ in 0..dice.below(4) {
        let link = match dice.below(2) {
            0 => dice.one(NAMES),
            _ => dice.one(ALIASES),
        };
        writeln!(text, "See [[{link}]], of rigging{}.", dice.below(9)).unwrap();
    }
    if dice.below(12) == 0 {
        text.insert(0, '\u{0}');
    }
    text
}

fn pages_in(folder: &Path, found: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(folder).unwrap().map(Result::unwrap).collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        match entry.file_type().unwrap().is_dir() {
            true => pages_in(&entry.path(), found),
            false => found.push(entry.path()),
        }
    }
}

/// Makes one change in the folder `root`, and says what it was.
fn change(root: &Path, dice: &mut Dice) -> String {
    let folder = root.join(dice.one(FOLDERS));
    let place = |dice: &mut Dice| {
        let name = match dice.below(6) {
            0 => format!("project-{}", dice.one(&["raft", "docs"])),
            1 => "boats".to_owned(),
            _ => dice.one(NAMES).to_owned(),
        };
        folder.join(format!("{name}.md"))
    };
    let mut there = Vec::new();
    pages_in(root, &mut there);
    let any = (!there.is_empty()).then(|| there[dice.below(there.len())].clone());
    match (dice.below(12), any) {
        (0, Some(any)) => {
            fs::remove_file(&any).unwrap();
            format!("remove {}", any.display())
        }
        (1, Some(any)) => {
            let to = place(dice);
            fs::create_dir_all(&folder).unwrap();
            fs::rename(&any, &to).unwrap();
            format!("move {} to {}", any.display(), to.display())
        }
        // Folders move and go with all that is in them.
        (2, _) if folder.exists() => {
            let mut to = root.join(dice.one(FOLDERS));
            if to.exists() || to.starts_with(&folder) {
                to = root.join(format!("notes/moved{}", dice.below(3)));
            }
            if to.exists() || to.starts_with(&folder) {
                fs::remove_dir_all(&folder).unwrap();
                return format!("remove all of {}", folder.display());
            }
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::rename(&folder, &to).unwrap();
            // It is written to under its new name, as nobody listed it yet.
            fs::write(to.join("rope.md"), page(dice)).unwrap();
            format!("move {} to {}", folder.display(), to.display())
        }
        (3, _) => {
            let policy = dice.one(POLICIES);
            match policy {
                "" => drop(fs::remove_file(root.join("brain.toml"))),
                policy => fs::write(root.join("brain.toml"), policy).unwrap(),
            }
            format!("policy {policy:?}")
        }
        #[cfg(unix)]
        (4, Some(any)) => {
            let to = place(dice);
            fs::create_dir_all(&folder).unwrap();
            let _ = fs::remove_file(&to);
            std::os::unix::fs::symlink(&any, &to).unwrap();
            format!("link {} to {}", to.display(), any.display())
        }
        _ => {
            let to = place(dice);
            fs::create_dir_all(&folder).unwrap();
            let _ = fs::remove_file(&to);
            fs::write(&to, page(dice)).unwrap();
            format!("write {}", to.display())
        }
    }
}

fn told(checked: &Checked) -> String {
    format!("{:#?}\n{:#?}", checked.problems, checked.warnings)
}

/// All that `brain` answers, by the question.
fn answers(brain: &Brain, root: &Path) -> BTreeMap<String, String> {
    let mut all = BTreeMap::new();
    let whole = brain.check(None).unwrap();
    all.insert("check".to_owned(), told(&whole));
    let mut paths = Vec::new();
    pages_in(root, &mut paths);
    let mut asked: Vec<String> = (paths.iter())
        .map(|path| {
            path.strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    asked.extend([
        "notes/keel.md".into(),
        "topics/boats/boats.md".into(),
        "gone/mast.md".into(),
    ]);
    // Named all at once, each finding comes as often as in the whole.
    let of_these = |checked: &Checked| -> Vec<String> {
        (checked.problems.iter())
            .filter(|found| found.paths.iter().any(|path| asked.contains(path)))
            .map(|found| format!("{found:?}"))
            .collect()
    };
    let named = brain.check(Some(&asked)).unwrap();
    assert_eq!(of_these(&named), of_these(&whole));
    for path in asked {
        let checked = brain.check(Some(std::slice::from_ref(&path))).unwrap();
        // All there is to say of a page that is there is in the whole.
        for finding in &checked.problems {
            assert!(whole.problems.contains(finding), "{path}: {finding:?}");
        }
        for finding in (whole.problems.iter()).filter(|found| found.paths.contains(&path)) {
            assert!(checked.problems.contains(finding), "{path}: {finding:?}");
        }
        all.insert(format!("check {path}"), told(&checked));
    }
    let names = NAMES
        .iter()
        .chain(ALIASES)
        .chain(&["boats", "project-raft"]);
    for name in names {
        let shown = match brain.show(name) {
            Err(error) => format!("{error:?}"),
            Ok(shown) => {
                let links = shown.links.iter().map(|link| ("links", link));
                let relations = shown.relations.iter().map(|(name, link)| (*name, link));
                let links: Vec<_> = (links.chain(relations))
                    .map(|(name, link)| {
                        let page = link.page.as_ref().map(|page| page.path.clone());
                        (name, link.target.clone(), page)
                    })
                    .collect();
                format!(
                    "{:#?}\n{}\n{:?}\n{links:#?}\n{:#?}\n{:#?}",
                    shown.page, shown.text, shown.others, shown.superseded_by, shown.linked_from
                )
            }
        };
        all.insert(format!("show {name}"), shown);
        for direction in [Direction::Out, Direction::In, Direction::Both] {
            let steps = brain.relations(name, direction, 2);
            all.insert(format!("{direction:?} of {name}"), format!("{steps:#?}"));
        }
        let entities = brain.entity(name, None).unwrap();
        let entities: Vec<_> = (entities.iter())
            .map(|entity| (&entity.page, &entity.linked_from))
            .collect();
        all.insert(format!("entity {name}"), format!("{entities:#?}"));
    }
    all.insert("map".into(), brain.map(None).unwrap());
    brain.caught_up();
    for words in ["rigging1", "keel rigging2", "canvas", "riging3"] {
        for is_archive in [false, true] {
            let asked = Search {
                words: words.into(),
                is_archive,
                limit: Some(100),
                ..Search::default()
            };
            let found = brain.search(&asked).unwrap();
            assert!(found.partial.is_none());
            // Pages that match alike come in the order they were written.
            let mut found: Vec<_> = (found.found.iter())
                .map(|one| {
                    format!(
                        "{} {:?} {:?}",
                        one.page.path, one.excerpt, one.superseded_by
                    )
                })
                .collect();
            found.sort();
            all.insert(
                format!("search {words} {is_archive}"),
                format!("{found:#?}"),
            );
        }
    }
    all
}

fn places(home: &Path, index: &str) -> Places {
    Places {
        pages: home.join("pages"),
        sources: home.join("sources"),
        index: home.join(index),
        model: None,
    }
}

fn follow(seed: u64) {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("pages");
    fs::create_dir(&root).unwrap();
    let mut dice = Dice(seed);
    let mut brain = Brain::open(&places(home.path(), "index")).unwrap();
    let mut made = Vec::new();
    for turn in 0..40 {
        for _ in 0..=dice.below(4) {
            made.push(change(&root, &mut dice));
        }
        // Started again, it goes on from what its index kept.
        if dice.below(6) == 0 {
            drop(brain);
            made.push(change(&root, &mut dice));
            brain = Brain::open(&places(home.path(), "index")).unwrap();
            made.push("start".into());
        }
        let policy = fs::read_to_string(root.join("brain.toml")).unwrap_or_default();
        if policy == POLICIES[3] {
            // It goes by the last policy that read, which one opened from
            // nothing never saw.
            let _ = brain.check(None).unwrap();
            continue;
        }
        let anew = Brain::open(&places(home.path(), &format!("index{turn}"))).unwrap();
        let (is, should) = (answers(&brain, &root), answers(&anew, &root));
        for (asked, should) in &should {
            let last = &made[made.len().saturating_sub(8)..];
            assert_eq!(&is[asked], should, "{asked}; seed {seed}, after {last:#?}");
        }
    }
}

#[test]
fn every_answer_after_many_changes_is_that_of_a_brain_opened_from_nothing() {
    std::thread::scope(|all| {
        for seed in 1..=8 {
            all.spawn(move || follow(seed * 7919));
        }
    });
}
