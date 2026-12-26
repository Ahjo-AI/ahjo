//! What must hold however a page is typed in, undone and saved while
//! somebody else changes it: no word is lost, on either side.
use super::*;
use std::collections::BTreeSet;

const PAGE: &str = "sea/tides.md";

struct Seeded(u64);

impl Seeded {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// The marks in `text`: each word typed here (`u1;`) or by somebody else
/// (`t1;`) is there once and has a number of its own.
fn marks(text: &str, whose: char) -> BTreeSet<String> {
    let marks = text.match_indices(';').filter_map(|(end, _)| {
        let word = text[..end].trim_end_matches(|c: char| c.is_ascii_digit());
        let number = &text[word.len()..end];
        (word.ends_with(whose) && !number.is_empty()).then(|| format!("{whose}{number};"))
    });
    marks.collect()
}

/// The page as it is typed in by the user and by somebody else.
struct Two<'a, 'b> {
    made: &'a Made,
    /// None while the brain is away.
    server: Option<Server>,
    app: Entity<BrainApp>,
    ed: Entity<Editor>,
    cx: &'b mut VisualTestContext,
    /// Saves fail too, and the brain goes away.
    is_rough: bool,
    seeded: Seeded,
    words: usize,
    /// Somebody else's marks that must be in the brain.
    theirs: BTreeSet<String>,
    did: Vec<String>,
}

impl Two<'_, '_> {
    /// Goes on for `steps`, saves and ends.
    fn go(mut self, steps: usize) {
        for _ in 0..steps {
            self.goes_on();
        }
        self.turns_back_to_the_words();
        self.saves();
        self.ends();
    }

    /// Said as it is done too, for a wait that never ends.
    fn does(&mut self, what: impl Into<String>) {
        let what = what.into();
        println!("{what}");
        self.did.push(what);
    }

    fn text(&mut self) -> String {
        self.ed.read_with(self.cx, |ed, cx| ed.text(cx).to_owned())
    }

    fn word(&mut self, whose: char) -> String {
        self.words += 1;
        format!("{whose}{};", self.words)
    }

    /// The end of a word of the page's own words.
    fn place(&mut self, text: &str) -> usize {
        let from = text.find("\n# ").unwrap() + 3;
        let ends = text[from..].char_indices().filter(|(i, c)| {
            let before = text[..from + i].chars().next_back();
            c.is_whitespace() && before.is_some_and(|c| !c.is_whitespace())
        });
        let ends: Vec<usize> = ends.map(|(i, _)| from + i).collect();
        ends[self.seeded.below(ends.len())]
    }

    fn choose(&mut self, chosen: std::ops::Range<usize>) {
        self.ed.update_in(self.cx, |ed, window, cx| {
            match &ed.code {
                Some(code) => code.update(cx, |c, cx| c.select(chosen, cx)),
                None => (ed.paper.document).update(cx, |d, cx| d.go_to(chosen, cx)),
            }
            ed.focus(window, cx);
        });
    }

    fn types(&mut self) {
        let text = self.text();
        let at = self.place(&text);
        self.choose(at..at);
        let word = self.word('u');
        if self.seeded.below(4) == 0 {
            self.cx.simulate_keystrokes("enter");
            self.cx.simulate_input(&word);
            self.cx.simulate_keystrokes("enter");
        } else {
            self.cx.simulate_input(&format!(" {word}"));
        }
        self.does(format!("types {word}"));
    }

    /// Takes out a word, whoever wrote it.
    fn erases(&mut self) {
        let text = self.text();
        let end = self.place(&text);
        let start = text[..end].rfind(char::is_whitespace).unwrap() + 1;
        let word = text[start..end].to_owned();
        self.choose(start..end);
        self.cx.simulate_keystrokes("backspace");
        let left = marks(&self.text(), 't');
        let word_has = marks(&word, 't');
        (self.theirs).retain(|mark| !word_has.contains(mark) || left.contains(mark));
        self.does(format!("erases {word}"));
    }

    fn steps(&mut self, key: &str) {
        let n = 1 + self.seeded.below(5);
        for _ in 0..n {
            self.cx.simulate_keystrokes(key);
        }
        self.does(format!("{key} {n} times"));
    }

    /// Undoes, saves, makes it again and saves that.
    fn goes_back_and_forth(&mut self) {
        for key in ["ctrl-z", "ctrl-y"] {
            self.steps(key);
            if !self.is_both() {
                self.saves();
            }
        }
    }

    fn somebody_else(&mut self) {
        let text = self.made.committed(PAGE);
        let word = self.word('t');
        let end = text.find("\n---\n").unwrap();
        let mut lines: Vec<&str> = text.split('\n').collect();
        let begins = lines
            .iter()
            .position(|line| line.starts_with("# "))
            .unwrap();
        let on = begins + self.seeded.below(lines.len() - begins - 1);
        let (new, did) = match self.seeded.below(5) {
            0 => {
                let head = text[..end].rfind("\nsummary:").unwrap();
                let line = head + 1 + text[head + 1..].find('\n').unwrap();
                (
                    format!("{} {word}{}", &text[..line], &text[line..]),
                    "the header",
                )
            }
            1 if on > begins && marks(lines[on], 'u').is_empty() => {
                for gone in marks(lines[on], 't') {
                    self.theirs.remove(&gone);
                }
                lines.remove(on);
                let text = lines.join("\n");
                return self.puts(&text, format!("somebody takes line {on}"));
            }
            2 => {
                let line = format!("\n{word}\n");
                lines.insert(on + 1, &line);
                (lines.join("\n"), "a paragraph")
            }
            _ => {
                let line = format!("{} {word}", lines[on]);
                lines[on] = &line;
                (lines.join("\n"), "a line")
            }
        };
        self.theirs.insert(word.clone());
        self.puts(&new, format!("somebody writes {word} in {did} ({on})"));
    }

    fn puts(&mut self, text: &str, did: String) {
        if text != self.made.committed(PAGE) {
            self.made.put(PAGE, text);
        }
        self.does(did);
    }

    fn is_both(&mut self) -> bool {
        self.ed.read_with(self.cx, |ed, _| ed.is_both())
    }

    fn save_ends(&mut self) {
        until(self.cx, "the save to end", |cx| {
            self.ed.read_with(cx, |ed, _| !ed.is_saving())
        });
    }

    /// Saves, picks a side wherever it is asked, and holds what both wrote
    /// against what the brain has then.
    fn saves(&mut self) {
        let mut mine = marks(&self.text(), 'u');
        self.does("saves");
        self.cx.simulate_keystrokes("ctrl-s");
        if self.seeded.below(3) == 0 && !self.is_both() {
            // Not to be judged by what was there as it began.
            match self.seeded.below(3) {
                0 => self.types(),
                1 => self.steps("ctrl-z"),
                _ => self.steps("ctrl-y"),
            }
            self.does("while it saves");
            self.save_ends();
            mine = marks(&self.text(), 'u');
            self.cx.simulate_keystrokes("ctrl-s");
        }
        self.save_ends();
        for _ in 0..8 {
            if !self.is_both() {
                break;
            }
            let seeded = &mut self.seeded;
            let (left, taken) = self.ed.update(self.cx, |ed, cx| {
                ed.show_both(true, cx);
                ed.picked(|| [Side::Mine, Side::Theirs][seeded.below(2)])
            });
            self.does(format!("leaves {left:?}"));
            for (whose, kept) in [('u', &mut mine), ('t', &mut self.theirs)] {
                let taken = marks(&taken, whose);
                kept.retain(|mark| taken.contains(mark) || !marks(&left, whose).contains(mark));
            }
            self.ed.update(self.cx, |ed, cx| ed.save(cx));
            self.save_ends();
        }
        let saved = self.made.committed(PAGE);
        let is_unsaved = self.ed.read_with(self.cx, |ed, cx| ed.unsaved(cx));
        assert!(!is_unsaved, "{:#?}", self.did);
        // Theirs comes in when the page is read again, had it nothing to save.
        let mut text = self.text();
        for n in 0..1000 {
            if text == saved {
                break;
            }
            if n % 200 == 0 {
                (self.app).update(self.cx, |a, cx| a.reader.update(cx, |r, cx| r.ask(cx)));
            }
            self.cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(10));
            text = self.text();
        }
        let on_show = self.app.read_with(self.cx, |a, _| a.editing.clone());
        assert_eq!(on_show.as_ref(), Some(&self.ed), "{:#?}", self.did);
        assert_eq!(text, saved, "{:#?}", self.did);
        let has = marks(&saved, 'u');
        let lost: Vec<_> = mine.difference(&has).collect();
        assert!(
            lost.is_empty(),
            "{lost:?} of the user's: {:#?}\n{saved}",
            self.did
        );
        self.are_there_once(&saved);
        self.theirs_are_there();
    }

    fn theirs_are_there(&mut self) {
        let saved = self.made.committed(PAGE);
        let has = marks(&saved, 't');
        let lost: Vec<_> = self.theirs.difference(&has).collect();
        assert!(
            lost.is_empty(),
            "{lost:?} of theirs: {:#?}\n{saved}",
            self.did
        );
    }

    /// Leaves the page and comes back to it, in an editor of its own.
    fn leaves(&mut self) {
        self.does("leaves the page");
        let mine = marks(&self.text(), 'u');
        turns_to(&self.app, "sea/kelp.md", self.cx);
        until_saved(&self.app, self.cx);
        self.theirs_are_there();
        turns_to(&self.app, PAGE, self.cx);
        self.ed = reading_in(&self.app, self.cx);
        self.save_ends();
        let has = marks(&self.text(), 'u');
        let lost: Vec<_> = mine.difference(&has).collect();
        assert!(
            lost.is_empty(),
            "{lost:?} did not come back: {:#?}",
            self.did
        );
    }

    fn turns_over(&mut self) {
        self.ed
            .update_in(self.cx, |ed, window, cx| ed.turn_over(window, cx));
        self.does("the Markdown");
    }

    fn turns_back_to_the_words(&mut self) {
        if self.is_both() && self.ed.read_with(self.cx, |ed, _| ed.is_both_shown()) {
            self.ed.update(self.cx, |ed, cx| ed.show_both(false, cx));
            self.does("back to the words");
        }
    }

    /// Presses Ctrl+S where nothing can come of it.
    fn saves_in_vain(&mut self, why: &str) {
        self.does(format!("saves in vain: {why}"));
        self.cx.simulate_keystrokes("ctrl-s");
        self.save_ends();
        self.turns_back_to_the_words();
    }

    /// The brain goes away, is typed on without, and comes back.
    fn is_away(&mut self) {
        self.does("the brain goes away");
        self.server = None;
        for _ in 0..1 + self.seeded.below(4) {
            match self.seeded.below(6) {
                0 | 1 => self.types(),
                2 => self.steps("ctrl-z"),
                3 => self.somebody_else(),
                4 => self.turns_over(),
                _ => self.saves_in_vain("away"),
            }
        }
        self.server = Some(self.made.serve());
        self.does("the brain is back");
    }

    /// The brain may not write where the page is.
    fn save_fails(&mut self) {
        let sea = self.made.pages().join("sea");
        let may_write = |is: bool| {
            let mut may = std::fs::metadata(&sea).unwrap().permissions();
            std::os::unix::fs::PermissionsExt::set_mode(&mut may, if is { 0o755 } else { 0o555 });
            std::fs::set_permissions(&sea, may).unwrap();
        };
        may_write(false);
        self.saves_in_vain("refused");
        may_write(true);
    }

    /// The brain takes what was typed, and its answer never comes.
    fn answer_is_lost(&mut self) {
        let (text, saved) = (self.text(), self.made.committed(PAGE));
        // Only over all that somebody else wrote does it take it.
        if !self.is_both() && marks(&saved, 't').is_subset(&marks(&text, 't')) {
            self.puts(&text, "the brain has it, unsaid".into());
        }
    }

    fn goes_on(&mut self) {
        self.turns_back_to_the_words();
        match self.seeded.below(if self.is_rough { 26 } else { 20 }) {
            0..5 => self.types(),
            5 => self.erases(),
            6..8 => self.steps("ctrl-z"),
            8 => self.steps("ctrl-y"),
            9..12 => self.somebody_else(),
            12..15 => self.saves(),
            15..18 => self.goes_back_and_forth(),
            18 => self.turns_over(),
            20 | 21 => self.is_away(),
            22 | 23 => self.save_fails(),
            24 | 25 => self.answer_is_lost(),
            _ if self.seeded.below(2) == 0 => self.leaves(),
            _ => {
                self.app.update(self.cx, |a, cx| a.look_again(cx));
                self.cx.run_until_parked();
                self.does("reads again");
            }
        }
        let text = self.text();
        self.are_there_once(&text);
    }

    fn are_there_once(&self, text: &str) {
        for mark in marks(text, 'u').union(&marks(text, 't')) {
            // `1;` of `u11;` is no mark: the letter begins it.
            let n = text.matches(&**mark).count();
            assert_eq!(n, 1, "{mark} is there {n} times: {:#?}\n{text}", self.did);
        }
    }

    /// Lets go of the app, and of what it holds open.
    fn ends(self) {
        drop(self.ed);
        lets_go(self.app, self.cx);
    }
}

/// Closes the window of `app`, and waits until nothing holds the app: what it
/// watches and keeps open goes with it.
fn lets_go(app: Entity<BrainApp>, cx: &mut VisualTestContext) {
    cx.update(|window, _| window.remove_window());
    let held = app.downgrade();
    drop(app);
    for _ in 0..1000 {
        cx.run_until_parked();
        if held.upgrade().is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("something holds the app");
}

/// A page of [`PAGE`]'s own, and its server.
fn a_page() -> (Made, Server) {
    let (made, server) = sea_and_wood();
    let lines = "One here.\n\nTwo here.\nThree here.\n\n- Four here.\n";
    made.put(
        PAGE,
        &format!("---\nsummary: Tides\n---\n# Tides\n\n{lines}"),
    );
    (made, server)
}

fn typed_by_two(seed: u64, steps: usize, cx: &mut TestAppContext) {
    let (made, server) = a_page();
    let (app, cx) = open((&made, &server.url), 1440., Some(PAGE), cx);
    let ed = writing(&app, cx);
    let two = Two {
        made: &made,
        server: Some(server),
        app,
        ed,
        cx,
        is_rough: false,
        seeded: Seeded(seed),
        words: 0,
        theirs: BTreeSet::new(),
        did: vec![format!("seed {seed:#x}")],
    };
    two.go(steps);
}

/// As [`typed_by_two`], begun with what a run that ended had kept, opened
/// while the brain is away; and saves fail, or their answer does not come.
fn typed_by_two_roughly(seed: u64, steps: usize, cx: &mut TestAppContext) {
    let (made, server) = a_page();
    let shown = ahjo_app_kit::link::server::runtime()
        .block_on(made.at(&[&server.url]).show(PAGE))
        .unwrap();
    let url = server.url.clone();
    // Read once, so that it is on this computer.
    {
        let (app, cx) = open((&made, &url), 1440., Some(PAGE), cx);
        reading_in(&app, cx);
        until_kept(&made);
        lets_go(app, cx);
    }
    drop(server);
    let mut seeded = Seeded(seed);
    let line = ["One here.", "Two here.", "- Four here."][seeded.below(3)];
    let draft = Draft {
        path: PAGE.into(),
        text: shown.text.replace(line, &format!("{line} u1;")),
        base: shown.text,
        version: Some(shown.version),
        goes_by_itself: true,
    };
    draft::keep_draft(&made.cache(), &draft).unwrap();
    let (app, cx) = open((&made, &url), 1440., Some(PAGE), cx);
    let ed = reading_in(&app, cx);
    let mut two = Two {
        made: &made,
        server: None,
        app,
        ed,
        cx,
        is_rough: true,
        seeded,
        words: 1,
        theirs: BTreeSet::new(),
        did: vec![format!("seed {seed:#x}, roughly, a draft of {line}")],
    };
    assert_eq!(two.text(), draft.text);
    for _ in 0..two.seeded.below(3) {
        two.somebody_else();
    }
    if two.seeded.below(2) == 0 {
        two.turns_over();
    }
    two.server = Some(made.serve());
    (two.app).update(two.cx, |a, cx| a.look_again(cx));
    let ed = two.ed.clone();
    until(two.cx, "the brain to be back", |cx| {
        ed.read_with(cx, |ed, _| ed.lock().is_none())
    });
    assert!(two.text().contains("u1;"), "{:#?}", two.did);
    two.saves();
    two.go(steps);
}

/// After each save the brain has every word of the user's text and every
/// word of somebody else's, but those the user took out or did not pick,
/// and each of them once.
#[gpui::test]
fn no_word_is_lost_however_a_page_is_typed_in(cx: &mut TestAppContext) {
    // More of them by hand: `ROUNDS=300 cargo nextest run no_word_is_lost`.
    let rounds = std::env::var("ROUNDS").map_or(1, |n| n.parse().unwrap());
    // Here words made again were lost, while a base was corrected afterwards.
    typed_by_two(0xcd02_ed7c_0cbe, 40, cx);
    // Here a change of theirs that one text of redo has not is found.
    typed_by_two(0x050c_368d_cc75, 40, cx);
    let mut seeds = Seeded(0x9e37_79b9_7f4a_7c15);
    for n in 0..rounds {
        let seed = 1 + seeds.below(1 << 48) as u64;
        println!("round {n}, seed {seed:#x}");
        typed_by_two_roughly(seed, 40, cx);
    }
}
