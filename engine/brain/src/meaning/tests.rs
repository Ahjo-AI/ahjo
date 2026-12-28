//! Vectors kept of pages that change, with a made-up model: a text means the
//! words in it, each at a place of its own.

use std::sync::atomic::AtomicUsize;
use std::time::Instant;

use super::*;
use crate::{Brain, Places, Search};

/// What the made-up model was asked, and whether it works.
#[derive(Default)]
struct Told {
    texts: Mutex<Vec<String>>,
    is_missing: AtomicBool,
    /// How many texts it still takes before it waits.
    left: AtomicUsize,
}

struct Words(Arc<Told>);

/// Each meaning, and the words that have it.
const MEANINGS: &[&[&str]] = &[
    &["boat", "vessel", "ship"],
    &["glue", "adhesive"],
    &["wage", "salary"],
];

impl Embed for Words {
    fn embed(&mut self, text: &str) -> Result<Vector, String> {
        let told = &self.0;
        lock(&told.texts).push(text.to_owned());
        while told.left.load(Ordering::SeqCst) == 0 {
            thread::sleep(Duration::from_millis(1));
        }
        told.left.fetch_sub(1, Ordering::SeqCst);
        let mut vector = [0; crate::model::SIZE];
        for (at, words) in MEANINGS.iter().enumerate() {
            if words.iter().any(|word| text.to_lowercase().contains(word)) {
                vector[at] = 100;
            }
        }
        Ok(vector)
    }

    fn embed_question(&mut self, question: &str) -> Result<Vector, String> {
        self.0.left.fetch_add(1, Ordering::SeqCst);
        self.embed(question)
    }
}

struct Home {
    dir: tempfile::TempDir,
    told: Arc<Told>,
}

const PLENTY: usize = 1_000_000;

impl Home {
    fn new(pages: &[(&str, &str)]) -> Home {
        let home = Home {
            dir: tempfile::tempdir().unwrap(),
            told: Arc::default(),
        };
        home.told.left.store(PLENTY, Ordering::SeqCst);
        std::fs::create_dir_all(home.places().pages).unwrap();
        for (path, text) in pages {
            home.write(path, text);
        }
        home
    }

    fn places(&self) -> Places {
        let at = |name| self.dir.path().join(name);
        Places {
            pages: at("pages"),
            sources: at("sources"),
            index: at("index"),
            model: None,
            policy: String::new(),
        }
    }

    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.places().pages.join(path), text).unwrap();
    }

    fn open(&self) -> Brain {
        let told = self.told.clone();
        Brain::open_with(
            &self.places(),
            Some(Box::new(move || {
                match told.is_missing.load(Ordering::SeqCst) {
                    true => Err("the model is missing".into()),
                    false => Ok(Box::new(Words(told.clone())) as Box<dyn Embed>),
                }
            })),
        )
        .unwrap()
    }

    /// The pages' texts the model was given since this was last asked.
    fn embedded(&self) -> Vec<String> {
        (std::mem::take(&mut *lock(&self.told.texts)).into_iter())
            .filter(|text| !text.ends_with('?'))
            .collect()
    }
}

const ASKED: &str = "how do we look after an old ship?";

fn ask(brain: &Brain, words: &str) -> (Vec<String>, Option<NotReady>) {
    let asked = Search {
        words: words.into(),
        ..Search::default()
    };
    let results = brain.search(&asked).unwrap();
    let found = (results.found.iter())
        .map(|one| one.page.slug.clone())
        .collect();
    (found, results.not_by_meaning)
}

fn until(what: &str, is_so: impl Fn() -> bool) {
    let started = Instant::now();
    while !is_so() {
        assert!(started.elapsed() < Duration::from_secs(60), "{what}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn ready(brain: &Brain) {
    until("every page has its vectors", || {
        ask(brain, ASKED).1.is_none()
    });
}

#[test]
fn a_question_finds_a_page_that_holds_none_of_its_words() {
    // Longer than what is read of a page's beginning, or of any piece of it.
    let tools = "Planes and saws. ".repeat(80);
    let bench = format!(
        "# Bench\n\n{tools}\n\n## Pots\n\n{tools}\n\n### Keeping\n\nAdhesive stays warm.\n\n\
         ## Pay\n\n{tools} The salary comes last.\n"
    );
    let home = Home::new(&[
        ("hull.md", "# Hull\n\nPaint each vessel in spring.\n"),
        ("bench.md", &bench),
    ]);
    let brain = home.open();
    ready(&brain);
    let find = |words: &str| {
        let asked = Search {
            words: words.into(),
            ..Search::default()
        };
        brain.search(&asked).unwrap().found
    };
    let found = find(ASKED);
    assert_eq!(found[0].page.slug, "hull");
    assert!(found[0].is_weak);
    assert_eq!(found[0].excerpt, "Paint each vessel in spring.");
    let found = find("what do they do with their glue?");
    assert_eq!(found[0].page.slug, "bench");
    assert_eq!(found[0].section.as_deref(), Some("Pots"));
    assert_eq!(found[0].excerpt, "Keeping: Adhesive stays warm.");
    let found = find("what is the wage of somebody new?");
    assert_eq!(found[0].page.slug, "bench");
    assert_eq!(found[0].section.as_deref(), Some("Pay"));
    // One word is looked for as it is.
    assert!(find("ship").is_empty());
}

#[test]
fn a_piece_is_read_after_the_names_it_stands_under() {
    let tools = "Planes and saws. ".repeat(80);
    let page =
        format!("# Log\n\n## Which glue for the keel?\n\n{tools}\n\n### Answer\n\n#1 is tar.\n");
    let home = Home::new(&[("log.md", &page), ("tar.md", "# Tar\n\nBlack.\n")]);
    ready(&home.open());
    let made = home.embedded();
    let piece = "Log\nWhich glue for the keel?\nAnswer\n#1 is tar.";
    assert!(made.iter().any(|text| text == piece), "{made:?}");
    let of_tar = made.iter().filter(|text| text.contains("Black")).count();
    assert_eq!(of_tar, 1, "its beginning holds all of it");
}

#[test]
fn a_page_named_in_full_is_no_weak_match_though_only_its_meaning_is_near() {
    let home = Home::new(&[
        ("vessel-care.md", "# Upkeep\n\nPaint the ship.\n"),
        ("mast.md", "# Mast\n\nTall.\n"),
    ]);
    let brain = home.open();
    ready(&brain);
    let asked = Search {
        words: "vessel care".into(),
        ..Search::default()
    };
    let found = brain.search(&asked).unwrap().found;
    assert_eq!(found[0].page.slug, "vessel-care");
    assert!(!found[0].is_weak && found[1].is_weak);
}

#[test]
fn a_few_words_that_no_page_matches_closely_are_looked_for_by_meaning() {
    let home = Home::new(&[
        ("hull.md", "# Hull\n\nPaint each vessel in spring.\n"),
        ("oars.md", "# Old oars\n\nOld oars are mended.\n"),
    ]);
    let brain = home.open();
    ready(&brain);
    let first = |words: &str| {
        let asked = Search {
            words: words.into(),
            ..Search::default()
        };
        let found = brain.search(&asked).unwrap().found;
        (found[0].page.slug.clone(), found[0].is_weak, found.len())
    };
    // By its words alone nothing at all would be found.
    assert_eq!(first("ship qqqqqqqq"), ("hull".into(), true, 2));
    home.embedded();
    assert_eq!(first("old oars"), ("oars".into(), false, 1));
    let asked = home.embedded();
    assert!(
        asked.is_empty(),
        "words that match need no model: {asked:?}"
    );
}

#[test]
fn an_edited_page_has_only_its_changed_parts_made_again() {
    // Two pieces, so that its beginning ends before the wood.
    let red = "Red. ".repeat(300);
    let hull = |wood: &str| format!("# Hull\n\n## Paint\n\n{red}\n\n## Wood\n\n{wood}\n");
    let home = Home::new(&[
        ("hull.md", &hull("Oak.")),
        ("pay.md", "# Pay\n\nEvery month.\n"),
    ]);
    let brain = home.open();
    ready(&brain);
    assert_eq!(home.embedded().len(), 5);

    home.write("hull.md", &hull("A ship of oak."));
    until("the changed section is found", || {
        ask(&brain, ASKED)
            .0
            .first()
            .is_some_and(|slug| slug == "hull")
    });
    ready(&brain);
    let again = home.embedded();
    assert_eq!(again, ["Hull\nWood\nA ship of oak."]);

    // A deleted page is not found, and the next start makes none again.
    std::fs::remove_file(home.places().pages.join("pay.md")).unwrap();
    until("a deleted page is gone", || {
        !ask(&brain, "what is the salary of a new hand?")
            .0
            .contains(&"pay".into())
    });
    drop(brain);
    let brain = home.open();
    ready(&brain);
    assert_eq!(ask(&brain, ASKED).0[0], "hull");
    assert_eq!(home.embedded(), Vec::<String>::new());
    drop(brain);

    // The words made again do not cost the vectors.
    std::fs::remove_file(home.places().index.join("words.sqlite")).unwrap();
    let brain = home.open();
    ready(&brain);
    assert_eq!(home.embedded(), Vec::<String>::new());
    // Nor do lost vectors cost the words.
    drop(brain);
    std::fs::remove_file(home.places().index.join(FILE)).unwrap();
    let brain = home.open();
    ready(&brain);
    assert_eq!(ask(&brain, ASKED).0[0], "hull");
    assert_eq!(home.embedded().len(), 4);
}

#[test]
fn while_vectors_are_made_words_answer_and_it_says_how_far_it_is() {
    let home = Home::new(&[
        ("hull.md", "# Hull\n\nA vessel.\n"),
        ("mast.md", "# Mast\n\nLook after it.\n"),
        ("pay.md", "# Pay\n\nEvery month.\n"),
    ]);
    home.told.left.store(1, Ordering::SeqCst);
    let brain = home.open();
    brain.caught_up();
    until("one page has its vectors", || {
        let building = NotReady::Building { done: 1, of: 3 };
        lock(&brain.meaning.as_ref().unwrap().shared.state).as_ref() == Some(&building)
    });
    let (found, why) = ask(&brain, ASKED);
    assert_eq!(found, ["mast"], "by its words alone");
    let told = "Searching by meaning has read 1 of 3 pages, so this went by the words alone.";
    assert_eq!(why.unwrap().told(), told);
    home.told.left.store(PLENTY, Ordering::SeqCst);
    ready(&brain);
    assert!(ask(&brain, ASKED).0.contains(&"hull".into()));
}

#[test]
fn a_page_that_changes_while_it_waits_gets_the_vectors_of_what_it_says_last() {
    let home = Home::new(&[
        ("hull.md", "# Hull\n\nThe first text.\n"),
        ("mast.md", "# Mast\n\nThe first text.\n"),
        ("pay.md", "# Pay\n\nThe first text.\n"),
        ("rope.md", "# Rope\n\nThe first text.\n"),
    ]);
    // The model is held with one page, and the others wait.
    home.told.left.store(0, Ordering::SeqCst);
    let brain = home.open();
    until("the model has a page", || {
        !lock(&home.told.texts).is_empty()
    });
    for text in ["The second text.", "A vessel, at last."] {
        home.write("hull.md", &format!("# Hull\n\n{text}\n"));
        home.write("mast.md", &format!("# Mast\n\n{text}\n"));
        brain.caught_up();
    }
    std::fs::remove_file(home.places().pages.join("pay.md")).unwrap();
    brain.caught_up();
    let first = home.embedded();
    home.told.left.store(PLENTY, Ordering::SeqCst);
    ready(&brain);

    let made = home.embedded();
    assert!(!made.iter().any(|text| text.contains("second")), "{made:?}");
    let of_pay = made.iter().any(|text| text.contains("Pay"));
    assert!(!of_pay, "deleted while it waited, or was made: {made:?}");
    let mut found = ask(&brain, ASKED).0;
    found.truncate(2);
    found.sort();
    assert_eq!(found, ["hull", "mast"], "{first:?}, then {made:?}");
    // The next start finds all of them made as they are now.
    drop(brain);
    let brain = home.open();
    ready(&brain);
    assert_eq!(home.embedded(), Vec::<String>::new());
}

#[test]
fn without_a_model_a_page_that_changes_often_waits_once() {
    let home = Home::new(&[("hull.md", "# Hull\n"), ("mast.md", "# Mast\n")]);
    let places = home.places();
    let folder = crate::folder::Folder::new(&places.pages, "", Default::default());
    let mut keeper = Keeper {
        root: places.pages,
        file: home.dir.path().join(FILE),
        open: Box::new(|| Err("the model is missing".into())),
        shared: Arc::default(),
        is_stopped: Arc::default(),
        followed: Files::default(),
        waiting: HashSet::new(),
        order: Vec::new(),
        fault: None,
    };
    for text in ["one", "one and two", "one, two and three"] {
        home.write("hull.md", &format!("# Hull\n\n{text}\n"));
        folder.look().unwrap();
        assert!(keeper.follow(&folder.now().unwrap()).is_err());
        assert_eq!((keeper.order.len(), keeper.waiting.len()), (2, 2));
    }
}

#[test]
fn without_its_model_it_finds_by_word_and_says_what_is_wrong() {
    let home = Home::new(&[("hull.md", "# Hull\n\nLook after a vessel.\n")]);
    home.told.is_missing.store(true, Ordering::SeqCst);
    let brain = home.open();
    brain.caught_up();
    let missing = || NotReady::Failed("the model is missing".into());
    until("it says what is wrong", || {
        ask(&brain, ASKED) == (vec!["hull".into()], Some(missing()))
    });
    assert_eq!(
        brain.meaning_fault().as_deref(),
        Some("the model is missing")
    );

    // Put right, it goes on with the next change.
    home.told.is_missing.store(false, Ordering::SeqCst);
    home.write("mast.md", "# Mast\n\nTall.\n");
    ready(&brain);
    assert_eq!(brain.meaning_fault(), None);
    assert_eq!(home.embedded().len(), 2);
}

#[test]
fn only_a_question_is_asked_by_its_meaning() {
    for asked in [
        "how do we look after an old ship?",
        "what did the crew say about pay",
        "the boat will not turn at all?",
        "where is the glue?",
    ] {
        assert!(is_question(asked), "{asked}");
    }
    for asked in ["old ship", "how to paint?", "keel oak glue tar rope mast"] {
        assert!(!is_question(asked), "{asked}");
    }
    assert!(!is_question(&format!("how {}?", "very ".repeat(200))));
}

#[test]
fn a_page_in_both_lists_comes_before_one_lower_in_one() {
    assert_eq!(join(&[1, 2, 3], &[], false), [1, 2, 3]);
    assert_eq!(join(&[], &[4, 5], true), [4, 5]);
    let first = |near: &[i64], is_weak| join(&[1, 2, 3], near, is_weak)[0];
    assert_eq!(first(&[2, 9, 8, 7], false), 2);
    // The nearest alone comes first only where no word says much.
    assert_eq!(first(&[9, 8, 7, 6], false), 1);
    assert_eq!(first(&[9, 8, 7, 6], true), 9);
}
