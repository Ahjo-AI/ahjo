//! What somebody hands the brain without knowing where in it that belongs: a
//! page in the inbox its policy names, read and found at once, which whoever
//! tends the brain puts in its place later. Each is committed as it is made.

use std::sync::PoisonError;

use ahjo_core::Error;

use crate::expiry::today;
use crate::front::{self, Value};
use crate::links::slug_of_path;
use crate::writes::{ADDING, From, Written, slug_of};
use crate::{Brain, sources};

/// The most letters of a page's title, its summary and its file's name.
const TITLE: usize = 120;
const SUMMARY: usize = 200;
const NAME: usize = 60;
/// How much of a document its page shows.
const EXCERPT: usize = 1500;

/// A whole text to keep as a source.
#[derive(Debug, Default)]
pub struct Document {
    pub title: String,
    pub text: String,
    /// The file it was, whose ending it keeps when that is one of a text.
    pub name: Option<String>,
    /// Where it came from, and when.
    pub origin: Option<String>,
    /// What it is about.
    pub subject: Option<String>,
    /// The chat that hands it over, where that is not the user's own agent.
    pub by: Option<String>,
}

/// A page for the inbox.
struct Unplaced<'a> {
    kind: &'a str,
    title: &'a str,
    summary: &'a str,
    fields: Vec<(&'a str, String)>,
    body: &'a str,
    origin: Option<&'a str>,
    by: Option<&'a str>,
}

impl Brain {
    /// Puts `text` in the inbox as a note called `title`, and says where that
    /// is. The same note twice on a day is one. `by` is the chat it is from,
    /// where that is not the user's own agent: the page and its commit say so.
    pub fn propose(
        &self,
        title: &str,
        summary: &str,
        text: &str,
        origin: Option<&str>,
        by: Option<&str>,
    ) -> Result<Written, Error> {
        self.unplaced(&Unplaced {
            kind: "note",
            title,
            summary,
            fields: Vec::new(),
            body: text,
            origin,
            by,
        })
    }

    /// Stores the document among the sources and puts the page that says what
    /// it is in the inbox. Says its hash too, and no version of a page that it
    /// had already. Where the page is refused the stored file stays, under its
    /// hash, and the next try uses it.
    pub fn ingest(&self, document: &Document) -> Result<(Written, String), Error> {
        let _adding = ADDING.lock().unwrap_or_else(PoisonError::into_inner);
        let now = self.folder.now()?;
        inbox(&now.policy)?;
        let name = document.name.as_deref().unwrap_or_default();
        let (hash, stored) = sources::keep(&self.sources, &document.text, name)?;
        if let Some(page) = now.pages.of_source(&hash) {
            let written = Written {
                path: page.path.clone(),
                ..Written::default()
            };
            return Ok((written, hash));
        }
        let written = self.unplaced(&Unplaced {
            kind: now.policy.source_kind(),
            title: &document.title,
            summary: &format!("Source: {}", document.title),
            fields: vec![
                ("sha256", hash.clone()),
                ("stored", "blob".into()),
                ("blob", stored.clone()),
                ("bytes", document.text.len().to_string()),
                ("origin_path", name.to_owned()),
                (
                    "subject",
                    slug_of(document.subject.as_deref().unwrap_or_default()),
                ),
                ("captured", today()),
            ],
            body: &described(&document.text),
            origin: document.origin.as_deref(),
            by: document.by.as_deref(),
        })?;
        // The user may have taken the same bytes out before the page named them.
        if !sources::is_stored(&self.sources, &stored) {
            sources::keep(&self.sources, &document.text, name)?;
            self.read_again(&written.path)?;
        }
        Ok((written, hash))
    }

    fn unplaced(&self, page: &Unplaced) -> Result<Written, Error> {
        let day = today();
        let title = cut(page.title, TITLE);
        let one = |value: &str| Value::One(value.to_owned());
        let mut fields = vec![
            ("kind", one(page.kind)),
            ("summary", one(&cut(page.summary, SUMMARY))),
        ];
        fields.extend(page.fields.iter().map(|(name, value)| (*name, one(value))));
        fields.extend(page.by.map(|by| ("origin", one(by))));
        fields.push(("updated", one(&day)));
        let origin = (page.origin.map(|origin| cut(origin, 500)))
            .filter(|origin| !origin.is_empty())
            .map_or_else(String::new, |origin| format!(" Where it is from: {origin}"));
        let text = format!(
            "{}# {title}\n\n{}\n\nHanded to the brain on {day}.{origin}\n",
            front::written(&fields),
            page.body.trim()
        );

        let now = self.folder.now()?;
        let inbox = inbox(&now.policy)?;
        let mut name = slug_of(&title);
        name.truncate(NAME);
        let name = match name.trim_end_matches('-') {
            "" => page.kind,
            name => name,
        };
        let mut at = 1;
        loop {
            let path = match at {
                1 => format!("{inbox}/{day}-{name}.md"),
                _ => format!("{inbox}/{day}-{name}-{at}.md"),
            };
            at += 1;
            // Another page of that name would be the one its links mean.
            let mut of_slug = now.pages.of_slug(slug_of_path(&path));
            if of_slug.any(|other| other.path != path) {
                continue;
            }
            let message = signed(&format!("Inbox: {}", cut(&title, NAME)), page.by);
            match self.write(&path, &text, message.as_str(), From::Nothing) {
                Err(error) if error.code == "page_exists" => {}
                done => return done,
            }
        }
    }
}

/// The chat that signed a commit, as [`signed`] has it do. A message may end
/// in brackets for other reasons, so `is_chat` says which names are a chat's.
pub fn signer<'a>(message: &'a str, is_chat: &dyn Fn(&str) -> bool) -> Option<&'a str> {
    let subject = message.lines().next()?.strip_suffix(')')?;
    let (_, name) = subject.rsplit_once('(')?;
    is_chat(name).then_some(name)
}

/// The message of a commit by the chat `by`, whose name its subject ends in.
pub fn signed(message: &str, by: Option<&str>) -> String {
    let Some(by) = by else {
        return message.to_owned();
    };
    let mut lines = message.trim().lines();
    // Git's subject is every line up to the first empty one.
    let subject: Vec<&str> = (lines.by_ref())
        .take_while(|line| !line.trim().is_empty())
        .flat_map(|line| line.split(char::is_control))
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    let rest: Vec<&str> = lines.collect();
    match (subject.join(" "), rest.join("\n")) {
        // No message is refused as one, not made of the name.
        (subject, _) if subject.is_empty() => String::new(),
        (subject, rest) if rest.is_empty() => format!("{subject} ({by})"),
        (subject, rest) => format!("{subject} ({by})\n\n{rest}"),
    }
}

/// What the page of a stored `text` says of it. A page is committed and goes
/// wherever the brain is pushed, so it shows nothing of a text that may hold a
/// password.
fn described(text: &str) -> String {
    let length = text.chars().count();
    if sources::holds_secret(text) {
        return format!(
            "Stored source, {length} characters. It seems to hold a password or a key, so \
             nothing of it is shown."
        );
    }
    let mut excerpt: String = text.chars().take(EXCERPT).collect();
    if length > EXCERPT {
        let more = length - EXCERPT;
        excerpt.push_str(&format!("\n\n[... {more} more characters in the source]"));
    }
    let fence = fence(&excerpt);
    format!("Stored source, {length} characters. Excerpt:\n\n{fence}text\n{excerpt}\n{fence}")
}

fn inbox(policy: &crate::policy::Policy) -> Result<&str, Error> {
    policy.inbox.as_deref().ok_or_else(|| {
        let message = "this brain has no inbox: its brain.toml names none. Write the page where \
                       it belongs";
        Error::new("no_inbox", message)
    })
}

/// `text` in one line of at most `most` letters.
fn cut(text: &str, most: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(most) {
        None => line,
        Some(_) => line.chars().take(most - 1).chain(['…']).collect(),
    }
}

/// A fence that nothing in `text` closes.
fn fence(text: &str) -> String {
    let longest = (text.split(|letter| letter != '~').map(str::len).max()).unwrap_or(0);
    "~".repeat(longest.max(2) + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chats_commit_ends_its_subject_in_its_name() {
        assert_eq!(signed("Mend it", None), "Mend it");
        assert_eq!(signed(" Mend it\n", Some("pine")), "Mend it (pine)");
        assert_eq!(signed("Mend\n\nWhy.", Some("pine")), "Mend (pine)\n\nWhy.");
        assert_eq!(signed(" ", Some("pine")), "");
        assert_eq!(signed("\u{1}", Some("pine")), "");
        // The name is the end of what Git takes for the subject.
        let two = "Mend it\nas asked (oak)\n \nWhy.\nHow.";
        assert_eq!(
            signed(two, Some("pine")),
            "Mend it as asked (oak) (pine)\n\nWhy.\nHow."
        );
        assert_eq!(signed("Mend\rit", Some("pine")), "Mend it (pine)");
    }

    #[test]
    fn a_line_is_cut_by_letters_and_a_fence_outlasts_its_text() {
        assert_eq!(cut(" a\n b ", 3), "a b");
        assert_eq!(cut("höyläys", 4), "höy…");
        assert_eq!(fence("a"), "~~~");
        assert_eq!(fence("a\n~~~~ b ~~"), "~~~~~");
    }
}
