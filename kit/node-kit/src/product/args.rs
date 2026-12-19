//! The words given to a product's own command, against the flags it takes.

use std::ops::RangeInclusive;

/// Why words do not read as the command line they were meant to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BadWords(pub String);

#[derive(Debug)]
pub struct Args {
    named: Vec<String>,
    /// Each flag given, in order, with its value.
    flags: Vec<(&'static str, String)>,
}

impl Args {
    /// Reads `words` for a command that takes these lists of `flags` and this
    /// many words of its own; `missing` says what to name when there are too
    /// few. A flag that ends in `=` takes a value, in `=2` two of them, in
    /// `=+` every word up to the next flag; each value is then one of the
    /// flag's [`Args::values`]. Words said about a flag (`--so is best`) are
    /// no flag, and after a lone `--` nothing is.
    pub fn read(
        words: &[String],
        flags: &[&[&'static str]],
        count: RangeInclusive<usize>,
        missing: &str,
    ) -> Result<Args, BadWords> {
        let mut args = Args {
            named: Vec::new(),
            flags: Vec::new(),
        };
        let mut words = words.iter().peekable();
        while let Some(word) = words.next() {
            if word == "--" {
                args.named.extend(words.by_ref().cloned());
                break;
            }
            if !is_flag(word) {
                args.named.push(word.clone());
                continue;
            }
            let (name, given) = match word.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (word.as_str(), None),
            };
            let (flag, takes) = (flags.iter().copied().flatten())
                .map(|flag| match flag.split_once('=') {
                    Some((flag, takes)) => (flag, Some(takes)),
                    None => (*flag, None),
                })
                .find(|(flag, _)| *flag == name)
                .ok_or_else(|| BadWords(format!("{name} is not a flag of this command")))?;
            let Some(takes) = takes else {
                if given.is_some() {
                    return Err(BadWords(format!("{name} takes no value")));
                }
                args.flags.push((flag, String::new()));
                continue;
            };
            let (least, most) = match takes {
                "2" => (2, 2),
                "+" if given.is_none() => (1, usize::MAX),
                _ => (1, 1),
            };
            let mut values: Vec<String> = given.into_iter().collect();
            while values.len() < most
                // Another flag is no value: `--name=--so` gives one that looks so.
                && let Some(word) = words.next_if(|word| !is_flag(word))
            {
                values.push(word.clone());
            }
            if values.len() < least {
                return Err(BadWords(match least {
                    1 => format!("{flag} needs a value"),
                    _ => format!("{flag} needs {least} values"),
                }));
            }
            args.flags
                .extend(values.into_iter().map(|value| (flag, value)));
        }
        if args.named.len() < *count.start() {
            return Err(BadWords(missing.to_owned()));
        }
        match args.named.get(*count.end()) {
            Some(extra) => Err(BadWords(format!("{extra:?} is one word too many"))),
            None => Ok(args),
        }
    }

    /// The command's own words.
    pub fn named(&self) -> &[String] {
        &self.named
    }

    pub fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|(name, _)| *name == flag)
    }

    /// The value last given to `flag`.
    pub fn value(&self, flag: &str) -> Option<&str> {
        self.values(flag).last()
    }

    pub fn values(&self, flag: &str) -> impl DoubleEndedIterator<Item = &str> {
        (self.flags.iter())
            .filter(move |(name, _)| *name == flag)
            .map(|(_, value)| value.as_str())
    }

    /// Every flag with its value, in the order given.
    pub fn flags(&self) -> impl Iterator<Item = (&'static str, &str)> {
        (self.flags.iter()).map(|(name, value)| (*name, value.as_str()))
    }

    pub fn number(&self, flag: &str) -> Result<Option<i64>, BadWords> {
        (self.value(flag))
            .map(|given| {
                (given.parse()).map_err(|_| BadWords(format!("{flag} is a number, not {given}")))
            })
            .transpose()
    }
}

/// Whether `word` is a flag, known or not, or the `--` that ends them.
fn is_flag(word: &str) -> bool {
    let name = word.split('=').next().unwrap_or(word);
    name.starts_with("--") && !name.contains(char::is_whitespace)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flag_is_never_the_value_of_another() {
        let read = |words: &[&str]| {
            let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
            Args::read(&words, &[&["--kind=", "--json"]], 0..=1, "name one")
        };
        let args = read(&["a", "--kind", "note", "--json"]).unwrap();
        assert_eq!(args.named(), ["a"]);
        assert!(args.has("--json") && args.value("--kind") == Some("note"));
        assert_eq!(
            read(&["--kind=--json"]).unwrap().value("--kind"),
            Some("--json")
        );
        for wrong in [
            &["--kind", "--json"][..],
            &["--kind"],
            &["--json=x"],
            &["a", "b"],
        ] {
            assert!(read(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn text_about_a_flag_is_text() {
        let read = |words: &[&str]| {
            let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
            Args::read(&words, &[&["--name=", "--so"]], 1..=2, "name one")
        };
        let args = read(&["--so is best", "--name", "--so, I say"]).unwrap();
        assert_eq!(args.named(), ["--so is best"]);
        assert_eq!(args.value("--name"), Some("--so, I say"));
        assert!(!args.has("--so"));
        assert_eq!(
            read(&["--name=a b", "x"]).unwrap().value("--name"),
            Some("a b")
        );
        let args = read(&["--so", "--", "--so", "--name"]).unwrap();
        assert_eq!(args.named(), ["--so", "--name"]);
        assert!(read(&["x", "--sew"]).is_err());
        assert!(read(&["x", "--name", "--"]).is_err());
    }

    #[test]
    fn a_flag_takes_as_many_values_as_it_says() {
        let read = |words: &[&str]| {
            let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
            let flags = &["--show=+", "--pair=2", "--so"];
            Args::read(&words, &[flags], 0..=1, "name one")
        };
        let words = ["--show", "a", "b", "--pair", "c", "d", "--show=e", "f"];
        let args = read(&words).unwrap();
        let given: Vec<_> = args.flags().collect();
        let (show, pair) = ("--show", "--pair");
        let expected = [
            (show, "a"),
            (show, "b"),
            (pair, "c"),
            (pair, "d"),
            (show, "e"),
        ];
        assert_eq!(given, expected);
        assert_eq!(args.named(), ["f"]);
        for wrong in [&["--show", "--so"][..], &["--pair", "c"], &["--pair=c"]] {
            assert!(read(wrong).is_err(), "{wrong:?}");
        }
    }
}
