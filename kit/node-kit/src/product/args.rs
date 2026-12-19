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
    /// Reads `words` for a command that takes these lists of `flags` (one
    /// that ends in `=` takes a value) and this many words of its own;
    /// `missing` says what to name when there are too few.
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
        let mut words = words.iter();
        while let Some(word) = words.next() {
            if !word.starts_with("--") {
                args.named.push(word.clone());
                continue;
            }
            let (name, given) = match word.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (word.as_str(), None),
            };
            let flag: &'static str = (flags.iter().copied().flatten().copied())
                .find(|flag| flag.trim_end_matches('=') == name)
                .ok_or_else(|| BadWords(format!("{name} is not a flag of this command")))?;
            let value = match (flag.strip_suffix('='), given) {
                (Some(_), Some(value)) => value,
                // Another flag is no value: `--name=--so` gives one that looks so.
                (Some(name), None) => (words.next())
                    .filter(|word| !word.starts_with("--"))
                    .ok_or_else(|| BadWords(format!("{name} needs a value")))?
                    .clone(),
                (None, None) => String::new(),
                (None, Some(_)) => return Err(BadWords(format!("{name} takes no value"))),
            };
            args.flags.push((flag.trim_end_matches('='), value));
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

    pub fn number(&self, flag: &str) -> Result<Option<i64>, BadWords> {
        (self.value(flag))
            .map(|given| {
                (given.parse()).map_err(|_| BadWords(format!("{flag} is a number, not {given}")))
            })
            .transpose()
    }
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
}
