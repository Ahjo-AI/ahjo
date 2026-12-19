//! One page: what its file says of it.

use std::sync::LazyLock;

use regex::Regex;

use crate::expiry::{self, Part, is_date};
use crate::front::{Fields, Value, split};
use crate::links::{links, slug_of_name, slug_of_path};
use crate::policy::{Policy, top};
use crate::relation::Relation;

/// A page's facts. Its text stays in its file.
#[derive(Clone, Debug, Default, PartialEq)]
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
    /// The last day it holds.
    pub expires: Option<String>,
    pub expired_on: Option<String>,
    /// Where an archived page was.
    pub expired_from: Option<String>,
    /// Parts of it that hold until a day, by the marker's line in the file,
    /// from 0.
    pub parts: Vec<Part>,
    pub(crate) front_lines: usize,
    pub(crate) errors: Vec<String>,
    pub(crate) expiry_errors: Vec<String>,
    /// Why its file could not be read. Nothing else is known of it then.
    pub(crate) fault: Option<String>,
}

impl Page {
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

    /// What it may be called: its slug, title and aliases, in lowercase.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for name in [&self.slug, &self.title].into_iter().chain(&self.aliases) {
            let name = name.trim().to_lowercase();
            if !name.is_empty() && !names.contains(&name) {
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
