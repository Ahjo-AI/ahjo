//! One page: what its file says of it.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::expiry::{self, Part, is_date};
use crate::front::{Fields, Value, split};
use crate::links::{links, slug_of_name, slug_of_path};
use crate::policy::{Policy, top};
use crate::relation::Relation;

/// A page's facts. Its text stays in its file.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Page {
    pub slug: String,
    /// From the top of the brain, with `/` between the parts.
    pub path: String,
    /// The folder at the top it is in; empty for a page in none.
    pub collection: String,
    pub is_archived: bool,
    pub kind: String,
    pub title: String,
    pub summary: String,
    pub facets: Vec<String>,
    pub aliases: Vec<String>,
    pub origin: String,
    /// What it declares to be: a person, a place. Empty for most pages.
    pub entity: String,
    pub(crate) relations: Vec<(Relation, String)>,
    pub(crate) links: Vec<String>,
    /// The name of its file among the brain's stored sources.
    pub(crate) stored: Option<String>,
    /// The day it says it was last gone over.
    pub updated: Option<String>,
    /// How many words its text has.
    pub words: u32,
    /// The last day it holds.
    pub expires: Option<String>,
    pub expired_on: Option<String>,
    /// Where an archived page was.
    pub expired_from: Option<String>,
    /// Parts of it that hold until a day, by the marker's line in the file,
    /// from 0.
    pub parts: Vec<Part>,
    /// How many lines its frontmatter is, which its file begins with.
    pub front_lines: usize,
    pub(crate) errors: Vec<String>,
    pub(crate) expiry_errors: Vec<String>,
    /// Why its file could not be read. Nothing else is known of it then.
    pub(crate) fault: Option<String>,
}

impl Page {
    /// The folders it is in, below the one at the top.
    pub(crate) fn folders(&self) -> impl Iterator<Item = &str> {
        let (folder, _) = self.path.rsplit_once('/').unwrap_or_default();
        folder.split('/').skip(1)
    }

    /// Whether `name` is one of its folders below the top, its origin or one
    /// of its facets. Its text may speak of `name` all the same.
    pub fn goes_by(&self, name: &str) -> bool {
        (self.folders())
            .chain([self.origin.as_str()])
            .chain(self.facets.iter().map(String::as_str))
            .any(|own| own.eq_ignore_ascii_case(name))
    }

    /// Whether its file could be read.
    pub(crate) fn is_read(&self) -> bool {
        self.fault.is_none()
    }

    /// The page at `path`, whose file could not be read.
    pub fn unread(path: &str, fault: String, policy: &Policy) -> Page {
        let slug = slug(path, policy);
        Page {
            title: slug.clone(),
            slug,
            path: path.to_owned(),
            collection: top(path).to_owned(),
            is_archived: top(path) == policy.archive,
            fault: Some(fault),
            ..Page::default()
        }
    }

    pub fn read(path: &str, text: &str, policy: &Policy) -> Page {
        static TITLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^#\s+(.+)$").unwrap());
        let split = split(text);
        let mut fields = Fields::read(&split);
        let is_archived = top(path) == policy.archive;
        let slug = slug(path, policy);

        let (mut parts, body_errors) = expiry::parts(split.body);
        let front_lines = split.front.matches('\n').count();
        for part in &mut parts {
            part.line += front_lines;
        }
        // What is wrong with its dates counts wherever the page is, so it
        // is kept apart from the rest.
        let (of_dates, errors) = std::mem::take(&mut fields.errors)
            .into_iter()
            .partition::<Vec<_>, _>(|error| {
                let line = error.strip_prefix("unreadable frontmatter line: ");
                error.starts_with("expires:")
                    || (line.and_then(|line| line.strip_prefix("expires"))).is_some_and(|rest| {
                        !rest.starts_with(|next: char| next.is_alphanumeric() || next == '_')
                    })
            });
        fields.errors = errors;
        let date = |fields: &Fields, name| match fields.get(name) {
            Some(Value::One(day)) if is_date(day) => Some(day.clone()),
            _ => None,
        };
        let expires = date(&fields, "expires");
        let mut expiry_errors = Vec::new();
        if expires.is_none() && fields.get("expires").is_some() {
            expiry_errors.push("expires: expected a valid YYYY-MM-DD date".to_owned());
        }
        expiry_errors.extend(body_errors);
        expiry_errors.extend(of_dates);

        let expired_from = match is_archived {
            true => Some(fields.one("expired_from")).filter(|from| !from.is_empty()),
            false => None,
        };
        let home = expired_from.as_deref().unwrap_or(path);
        let mut kind = fields.one("kind");
        if kind.is_empty() {
            let default = policy.collection(top(home));
            kind = (default.and_then(|known| known.default_kind.clone())).unwrap_or_default();
        }
        let links = match is_archived {
            // Why it was archived may name what replaced it.
            true => {
                let why = fields.many("review_reason").join("\n");
                links(&format!("{}\n{why}", split.body), home)
            }
            false => links(split.body, home),
        };
        let relations = relations(&mut fields);
        let entity = entity(&mut fields, policy);
        Page {
            title: (TITLE.captures(split.body))
                .map_or_else(|| slug.clone(), |title| title[1].trim().to_owned()),
            slug,
            path: path.to_owned(),
            collection: top(path).to_owned(),
            is_archived,
            kind,
            summary: fields.one("summary"),
            facets: fields.many("facets"),
            aliases: fields.many("aliases"),
            origin: fields.one("origin"),
            entity,
            relations,
            links,
            stored: stored(&fields),
            updated: date(&fields, "updated"),
            words: split.body.split_whitespace().count() as u32,
            expires,
            expired_on: date(&fields, "expired_on"),
            expired_from,
            parts,
            front_lines,
            errors: fields.errors,
            expiry_errors,
            fault: None,
        }
    }

    /// Whether its text links to `other` by one of its names.
    pub fn links_to(&self, other: &Page) -> bool {
        let names = other.names();
        (self.links.iter()).any(|link| names.contains(&link.to_lowercase()))
    }

    /// What it may be called: its slug, title and aliases, in lowercase.
    pub fn names(&self) -> Vec<String> {
        let (mut names, mut known) = (Vec::new(), HashSet::new());
        for name in [&self.slug, &self.title].into_iter().chain(&self.aliases) {
            let name = name.trim().to_lowercase();
            if !name.is_empty() && known.insert(name.clone()) {
                names.push(name);
            }
        }
        names
    }

    /// Whether it was kept as it was received, where an archived page was
    /// counting.
    pub(crate) fn is_record(&self, policy: &Policy) -> bool {
        let home = self.expired_from.as_deref().unwrap_or(&self.path);
        policy.is_record(home, &self.kind)
    }
}

/// The name of the file a source page was made from. Where the store was when
/// the page was written does not matter: the name is the file's hash.
fn stored(fields: &Fields) -> Option<String> {
    let one = |name| match fields.get(name) {
        Some(Value::One(said)) => said.trim(),
        _ => "",
    };
    let file = one("blob");
    let name = file.rsplit(['/', '\\']).next()?;
    let hash = name.split('.').next()?;
    let said = one("sha256");
    let is_kept = !["external", "url"].contains(&one("stored"));
    (is_kept && !hash.is_empty() && (said.is_empty() || said == hash)).then(|| name.to_owned())
}

/// A part of a page's file, as [`section`] finds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Section<'a> {
    pub name: &'a str,
    /// Its heading and all that is under it.
    pub text: &'a str,
    /// Where it begins in the file, in bytes.
    pub at: usize,
}

/// The one section called `name`, as a search names it, in the file `text`.
/// Where not exactly one is, all there are.
pub fn section<'a>(text: &'a str, name: &str) -> Result<Section<'a>, Vec<Section<'a>>> {
    let split = split(text);
    let before = split.front.len();
    let all: Vec<Section> = (places(split.body).into_iter())
        .map(|(name, at)| Section {
            name,
            text: &split.body[at.clone()],
            at: before + at.start,
        })
        .collect();
    let mut named = all.iter().filter(|section| section.name == name.trim());
    match (named.next(), named.next()) {
        (Some(one), None) => Ok(*one),
        _ => Err(all),
    }
}

/// The sections of `body` under a heading of the second level, each with its
/// heading: a page's main parts. A heading inside code is an example.
pub(crate) fn sections(body: &str) -> Vec<(&str, &str)> {
    (places(body).into_iter())
        .map(|(name, at)| (name, &body[at]))
        .collect()
}

/// Whether a `line` that starts with backticks has its code in itself, such as
/// "```let x```", and so opens no block.
pub(crate) fn is_inline(line: &str) -> bool {
    line.starts_with('`') && line.trim_start_matches('`').contains('`')
}

fn places(body: &str) -> Vec<(&str, Range<usize>)> {
    let (mut found, mut open) = (Vec::new(), None::<(&str, usize)>);
    for heading in headings(body).into_iter().filter(|one| one.level <= 2) {
        if let Some((name, from)) = open.take() {
            found.push((name, from..heading.line.start));
        }
        open = (heading.level == 2 && !heading.name.is_empty())
            .then_some((heading.name, heading.line.start));
    }
    if let Some((name, from)) = open {
        found.push((name, from..body.len()));
    }
    found
}

/// A piece of a page, short enough to be read whole for its meaning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Piece<'a> {
    /// The section of the second level it is in, as [`sections`] names it.
    pub section: Option<&'a str>,
    /// The nearest heading above it, of any level.
    pub heading: &'a str,
    pub text: &'a str,
}

/// All of `body` but its headings, in pieces of up to `most` letters: a new
/// one at each heading, and in a long text between two words.
pub(crate) fn pieces<'a>(body: &'a str, most: usize) -> Vec<Piece<'a>> {
    let (mut found, mut section, mut heading, mut from) = (Vec::new(), None, "", 0);
    let mut add = |section, heading, mut text: &'a str| {
        loop {
            text = text.trim();
            if text.is_empty() {
                return;
            }
            let end = match text.char_indices().nth(most) {
                None => text.len(),
                Some((end, next)) if next.is_whitespace() => end,
                // A word longer than a piece is cut.
                Some((end, _)) => text[..end].rfind(char::is_whitespace).unwrap_or(end),
            };
            let (piece, rest) = text.split_at(end);
            found.push(Piece {
                section,
                heading,
                text: piece,
            });
            text = rest;
        }
    };
    for next in headings(body) {
        add(section, heading, &body[from..next.line.start]);
        if next.level <= 2 {
            section = (next.level == 2 && !next.name.is_empty()).then_some(next.name);
        }
        (heading, from) = (next.name, next.line.end);
    }
    add(section, heading, &body[from..]);
    found
}

struct Heading<'a> {
    level: usize,
    name: &'a str,
    line: Range<usize>,
}

/// The headings of `body`. One inside code is an example.
fn headings(body: &str) -> Vec<Heading<'_>> {
    static HEADING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^ {0,3}(#{1,6})[ \t]+(.*?)(?:[ \t]+#+)?[ \t]*$").unwrap());
    let mut found = Vec::new();
    let (mut at, mut fence) = (0, None::<&str>);
    for line in body.split_inclusive('\n') {
        let said = line.trim_end();
        let bare = said.trim_start();
        let mark = &bare[..bare.len() - bare.trim_start_matches(['`', '~']).len()];
        let is_mark = said.len() - bare.len() < 4
            && mark.len() >= 3
            && mark.bytes().all(|byte| byte == mark.as_bytes()[0])
            && !is_inline(bare);
        match fence {
            Some(opened) => {
                if is_mark && mark.starts_with(opened) && bare == mark {
                    fence = None;
                }
            }
            None if is_mark => fence = Some(mark),
            None => {
                if let Some(heading) = HEADING.captures(said) {
                    found.push(Heading {
                        level: heading[1].len(),
                        name: heading.get(2).map_or("", |name| name.as_str().trim()),
                        line: at..at + line.len(),
                    });
                }
            }
        }
        at += line.len();
    }
    found
}

pub(crate) fn slug(path: &str, policy: &Policy) -> String {
    // The parts moved out of a page that is its folder's README.
    if top(path) == policy.archive
        && let Some(folder) = path.strip_suffix("/README-parts.md")
    {
        return format!("{}-parts", folder.rsplit('/').next().unwrap_or(folder));
    }
    slug_of_path(path).to_owned()
}

fn entity(fields: &mut Fields, policy: &Policy) -> String {
    let entity = match fields.get("entity") {
        None => return String::new(),
        Some(Value::One(entity)) => entity.trim().to_owned(),
        Some(Value::Many(_)) => String::new(),
    };
    if entity.is_empty() {
        let known = (policy.entities.as_ref())
            .map(|known| format!("; one of {}", known.join(", ")))
            .unwrap_or_default();
        let error = format!("entity: one type, such as `entity: person`{known}");
        fields.errors.push(error);
    }
    entity
}

fn relations(fields: &mut Fields) -> Vec<(Relation, String)> {
    static TARGET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\[\[([^\]|#]+)\]\]$").unwrap());
    let (mut found, mut errors) = (Vec::new(), Vec::new());
    for (name, value) in fields.iter() {
        let items = match value {
            Value::One(one) => std::slice::from_ref(one),
            Value::Many(items) => items,
        };
        let targets: Option<Vec<String>> = (items.iter())
            .map(|item| Some(slug_of_name(&TARGET.captures(item.trim())?[1]).to_owned()))
            .collect();
        match (Relation::named(name), targets, value) {
            (Some(relation), Some(targets), Value::Many(items)) if !items.is_empty() => {
                found.extend(targets.into_iter().map(|target| (relation, target)));
            }
            (Some(_), ..) => errors.push(format!(
                "{name}: a quoted list of wikilinks, such as {name}: [\"[[slug]]\"]"
            )),
            (None, Some(targets), _) if !targets.is_empty() => errors.push(format!(
                "{name}: not a relationship type; one of {}, or link it in the text",
                Relation::ALL.map(Relation::name).join(", ")
            )),
            _ => {}
        }
    }
    fields.errors.extend(errors);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_hold_all_of_a_page_under_their_headings() {
        let body =
            "# T\nintro\n## One\naa bb cc\n### Q\n```sh\n# not\n```\n## Two\nääääää\n# U\nd\n";
        let all: Vec<_> = (pieces(body, 5).into_iter())
            .map(|one| (one.section, one.heading, one.text))
            .collect();
        assert_eq!(
            all,
            [
                (None, "T", "intro"),
                (Some("One"), "One", "aa bb"),
                (Some("One"), "One", "cc"),
                (Some("One"), "Q", "```sh"),
                (Some("One"), "Q", "# not"),
                (Some("One"), "Q", "```"),
                (Some("Two"), "Two", "äääää"),
                (Some("Two"), "Two", "ä"),
                (None, "U", "d"),
            ]
        );
        assert!(pieces("# T\n\n## Bare\n", 5).is_empty());
    }

    #[test]
    fn a_section_is_what_stands_under_a_second_level_heading() {
        let body =
            "# T\nintro\n## One\na\n### Small\nb\n```md\n## Not\n```\n## Two ##\nc\n# U\nd\n";
        assert_eq!(
            sections(body),
            [
                ("One", "## One\na\n### Small\nb\n```md\n## Not\n```\n"),
                ("Two", "## Two ##\nc\n"),
            ]
        );
    }

    #[test]
    fn a_line_with_its_code_in_itself_opens_no_block() {
        let body = "```let x```\n## One\na\n```rust\n## Not\n```\n## Two\nb\n";
        let names: Vec<&str> = sections(body).iter().map(|(name, _)| *name).collect();
        assert_eq!(names, ["One", "Two"]);
    }

    #[test]
    fn a_section_is_found_whatever_space_is_around_its_name() {
        let text = "# T\n## \u{a0}One\u{a0}\na\n## \u{a0}Two\u{a0} ##\nb\n";
        for name in ["One", "\u{a0}One", "Two"] {
            assert_eq!(section(text, name).unwrap().name, name.trim(), "{name:?}");
        }
    }

    #[test]
    fn a_section_is_found_by_its_name_where_only_one_has_it() {
        let text = "---\nkind: note\n---\n# Pä\n## One\na\n## Two\nb\n## Two\nc\n";
        let one = section(text, " One ").unwrap();
        assert_eq!((one.name, one.text), ("One", "## One\na\n"));
        assert_eq!(&text[one.at..one.at + one.text.len()], one.text);
        for name in ["Two", "Three", "one"] {
            let all = section(text, name).unwrap_err();
            let names: Vec<&str> = all.iter().map(|one| one.name).collect();
            assert_eq!(names, ["One", "Two", "Two"], "{name}");
        }
    }

    #[test]
    fn only_the_expires_field_is_a_fault_of_its_dates() {
        let read = |line: &str| {
            let text = format!("---\n{line}\n---\n# T\n");
            let page = Page::read("notes/t.md", &text, &Policy::default());
            (page.expiry_errors.len(), page.errors.len())
        };
        assert_eq!(read("expires_extra;bad"), (0, 1));
        assert_eq!(read("expires;bad"), (1, 0));
    }
}
