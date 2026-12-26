//! What must hold however a page is typed in, undone and saved while
//! somebody else changes it: no word is lost, on either side.
use super::*;
use ahjo_app_kit::widgets::merge::Side;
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
    app: Entity<BrainApp>,
    ed: Entity<Editor>,
    cx: &'b mut VisualTestContext,
    seeded: Seeded,
    words: usize,
    /// Somebody else's marks that must be in the brain.
    theirs: BTreeSet<String>,
    did: Vec<String>,
}

impl Two<'_, '_> {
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
        self.did.push(format!("types {word}"));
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
        self.did.push(format!("erases {word}"));
    }

    fn steps(&mut self, key: &str) {
        let n = 1 + self.seeded.below(5);
        for _ in 0..n {
            self.cx.simulate_keystrokes(key);
        }
        self.did.push(format!("{key} {n} times"));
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
        self.did.push(did);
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
        self.did.push("saves".into());
        self.cx.simulate_keystrokes("ctrl-s");
        if self.seeded.below(3) == 0 && !self.is_both() {
            // Not to be judged by what was there as it began.
            match self.seeded.below(3) {
                0 => self.types(),
                1 => self.steps("ctrl-z"),
                _ => self.steps("ctrl-y"),
            }
            self.did.push("while it saves".into());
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
            self.did.push(format!("leaves {left:?}"));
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
        self.did.push("leaves the page".into());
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

    fn goes_on(&mut self) {
        if self.is_both() && self.ed.read_with(self.cx, |ed, _| ed.is_both_shown()) {
            self.ed.update(self.cx, |ed, cx| ed.show_both(false, cx));
            self.did.push("back to the words".into());
        }
        match self.seeded.below(20) {
            0..5 => self.types(),
            5 => self.erases(),
            6..8 => self.steps("ctrl-z"),
            8 => self.steps("ctrl-y"),
            9..12 => self.somebody_else(),
            12..15 => self.saves(),
            15..18 => self.goes_back_and_forth(),
            18 => {
                self.ed
                    .update_in(self.cx, |ed, window, cx| ed.turn_over(window, cx));
                self.did.push("the Markdown".into());
            }
            _ if self.seeded.below(2) == 0 => self.leaves(),
            _ => {
                self.app.update(self.cx, |a, cx| a.look_again(cx));
                self.cx.run_until_parked();
                self.did.push("reads again".into());
            }
        }
    }
}

fn typed_by_two(seed: u64, steps: usize, cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let lines = "One here.\n\nTwo here.\nThree here.\n\n- Four here.\n";
    made.put(
        PAGE,
        &format!("---\nsummary: Tides\n---\n# Tides\n\n{lines}"),
    );
    let (app, cx) = open((&made, &server.url), 1440., Some(PAGE), cx);
    let ed = writing(&app, cx);
    let mut two = Two {
        made: &made,
        app,
        ed,
        cx,
        seeded: Seeded(seed),
        words: 0,
        theirs: BTreeSet::new(),
        did: vec![format!("seed {seed:#x}")],
    };
    for _ in 0..steps {
        two.goes_on();
    }
    if two.ed.read_with(two.cx, |ed, _| ed.is_both()) {
        two.ed.update(two.cx, |ed, cx| ed.show_both(false, cx));
    }
    two.saves();
}

/// After each save the brain has every word of the user's text and every
/// word of somebody else's, but those the user took out or did not pick.
#[gpui::test]
fn no_word_is_lost_however_a_page_is_typed_in(cx: &mut TestAppContext) {
    // More of them by hand: `ROUNDS=300 cargo nextest run no_word_is_lost`. Each
    // round's app watches its folder until the test ends, and a user may have
    // 1024 such watches at once.
    let rounds = std::env::var("ROUNDS").map_or(2, |n| n.parse().unwrap());
    // Here words made again were lost, while a base was corrected afterwards.
    typed_by_two(0xcd02_ed7c_0cbe, 40, cx);
    let mut seeds = Seeded(0x9e37_79b9_7f4a_7c15);
    for _ in 0..rounds {
        let seed = 1 + seeds.below(1 << 48) as u64;
        typed_by_two(seed, 40, cx);
    }
}
