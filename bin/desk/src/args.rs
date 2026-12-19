//! A command's words, against the flags it takes.

use crate::Failed;

/// What every command takes.
const COMMON: &[&str] = &["--json", "--project="];

pub struct Args {
    named: Vec<String>,
    /// Each flag given, in order, with its value.
    flags: Vec<(&'static str, String)>,
}

impl Args {
    /// Reads `words` for a command that takes these `flags` (one that ends
    /// in `=` takes a value) and `count` words of its own.
    pub fn read(
        words: &[String],
        flags: &'static [&'static str],
        count: usize,
    ) -> Result<Args, Failed> {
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
            let flag = (flags.iter().chain(COMMON))
                .find(|flag| flag.trim_end_matches('=') == name)
                .ok_or_else(|| Failed::usage(format!("{name} is not a flag of this command")))?;
            let value = match (flag.strip_suffix('='), given) {
                (Some(_), Some(value)) => value,
                (Some(name), None) => (words.next())
                    .ok_or_else(|| Failed::usage(format!("{name} needs a value")))?
                    .clone(),
                (None, None) => String::new(),
                (None, Some(_)) => {
                    return Err(Failed::usage(format!("{name} takes no value")));
                }
            };
            args.flags.push((flag.trim_end_matches('='), value));
        }
        match args.named.len() {
            given if given == count => Ok(args),
            given if given < count => Err(Failed::usage("name an ask, such as Q1")),
            _ => Err(Failed::usage(format!(
                "{:?} is one word too many",
                args.named[count]
            ))),
        }
    }

    /// The ask a command names. Only of one that takes a word.
    pub fn id(&self) -> &str {
        &self.named[0]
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

    pub fn number(&self, flag: &str) -> Result<Option<i64>, Failed> {
        (self.value(flag))
            .map(|given| {
                (given.parse())
                    .map_err(|_| Failed::usage(format!("{flag} is a number, not {given}")))
            })
            .transpose()
    }
}
