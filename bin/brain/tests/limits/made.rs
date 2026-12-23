//! A made-up brain of any size: pages with sections, kinds, aliases,
//! relationships and links, in words as unevenly common as a language's.
//! The same number of pages is the same brain in every run.

use std::fmt::Write;
use std::path::Path;

/// Numbers that are the same in every run.
pub struct Dice(u64);

impl Dice {
    pub fn new() -> Dice {
        Dice(0x9E37_79B9_7F4A_7C15)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 >> 11
    }

    pub fn below(&mut self, most: usize) -> usize {
        (self.next() % most as u64) as usize
    }

    /// From 0 to 1.
    fn part(&mut self) -> f64 {
        self.next() as f64 / (1u64 << 53) as f64
    }
}

/// How many words the made-up language has.
const WORDS: usize = 200_000;

/// The `at`th most common word.
pub fn word(mut at: usize) -> String {
    const CONSONANTS: &[u8] = b"bdfgklmnprstvz";
    const VOWELS: &[u8] = b"aeiou";
    let mut word = String::new();
    loop {
        word.push(CONSONANTS[at % 14].into());
        at /= 14;
        word.push(VOWELS[at % 5].into());
        at /= 5;
        if at == 0 {
            break;
        }
    }
    word.push('k');
    word
}

struct Language {
    words: Vec<String>,
    /// Which word each of many throws gives, by how common it is.
    thrown: Vec<u32>,
}

impl Language {
    fn new() -> Language {
        let share = |at: usize| 1.0 / (at as f64 + 2.7);
        let all: f64 = (0..WORDS).map(share).sum();
        let throws = 1 << 21;
        let mut thrown = Vec::with_capacity(throws);
        let mut sum = 0.0;
        for at in 0..WORDS {
            sum += share(at) / all;
            thrown.resize((sum * throws as f64) as usize, at as u32);
        }
        Language {
            words: (0..WORDS).map(word).collect(),
            thrown,
        }
    }

    fn say(&self, dice: &mut Dice, words: usize, into: &mut String) {
        for at in 0..words {
            if at > 0 {
                into.push(' ');
            }
            let thrown = self.thrown[dice.below(self.thrown.len())];
            into.push_str(&self.words[thrown as usize]);
        }
    }
}

/// Where the page `at` is, from the top of the brain.
pub fn path(at: usize) -> String {
    format!("notes/t{}/{}.md", at / 1000, slug(at))
}

pub fn slug(at: usize) -> String {
    format!("p{at}")
}

pub const POLICY: &str = "[collections.notes]\n[kinds.topic]\n[kinds.note]\n";

/// Makes `pages` pages in the folder `into`, of `bytes` each on average.
pub fn brain(into: &Path, pages: usize, bytes: usize) {
    let (language, mut dice) = (Language::new(), Dice::new());
    std::fs::write(into.join("brain.toml"), POLICY).unwrap();
    for at in 0..pages {
        if at % 1000 == 0 {
            std::fs::create_dir_all(into.join(path(at)).parent().unwrap()).unwrap();
        }
        std::fs::write(
            into.join(path(at)),
            page(&language, &mut dice, at, pages, bytes),
        )
        .unwrap();
    }
}

fn page(language: &Language, dice: &mut Dice, at: usize, pages: usize, bytes: usize) -> String {
    // Most are short and a few are very long.
    let long = 0.6 * (-(1.0 - dice.part()).ln()).powf(1.5);
    let words = (bytes as f64 * long / 6.5) as usize / 3 + 5;
    let kind = ["note", "note", "topic"][at % 3];
    let mut text = format!("---\nkind: {kind}\nsummary: \"");
    language.say(dice, 12, &mut text);
    text.push('"');
    if at % 2 == 1 {
        write!(text, "\naliases: [\"other name {at}\"]").unwrap();
    }
    if at.is_multiple_of(50) {
        text.push_str("\nentity: thing");
    }
    if at.is_multiple_of(3) {
        // Entities are what pages are about.
        let about = slug(dice.below(pages.div_ceil(50)) * 50);
        write!(text, "\nabout: [\"[[{about}]]\"]").unwrap();
    }
    text.push_str("\n---\n# ");
    language.say(dice, 5, &mut text);
    text.push_str("\n\n");
    language.say(dice, words, &mut text);
    for _ in 0..2 {
        text.push_str("\n\n## ");
        language.say(dice, 4, &mut text);
        text.push_str("\n\n");
        language.say(dice, words, &mut text);
    }
    text.push_str("\n\nSee ");
    for link in 0..6 {
        // One of the six is a page that very many link to.
        let to = dice.below(if link == 0 { pages.min(50) } else { pages });
        write!(text, "[[{}]], ", slug(to)).unwrap();
    }
    text.push_str("and more.\n");
    text
}
