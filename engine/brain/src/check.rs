//! What is wrong in a brain. A problem is for whoever wrote the page to fix;
//! a warning never refuses a page.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, LazyLock};

use regex::Regex;

use crate::commits::is_gone;
use crate::expiry::today;
use crate::front::split;
use crate::links::{CODE, broken_over_lines, decoded, links, without_code};
use crate::page::{self, Page};
use crate::pages::{self, Edge, Files, Pages};
use crate::policy::{self, Policy, is_inside, retired_words, top};
use crate::relation::Relation;

/// One thing found wrong.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    /// The pages it is about.
    pub paths: Vec<String>,
    /// All of it in a line, the page's path included.
    pub text: String,
    /// The same for whoever wrote a page of `paths` and may read no other: it
    /// names no other page and tells of no file of this machine. None where
    /// nothing is left to say.
    pub unread: Option<String>,
}

impl Finding {
    /// One whose text tells nothing but what is wrong with its own pages.
    pub fn plain(paths: Vec<String>, text: String) -> Finding {
        Finding {
            unread: Some(text.clone()),
            paths,
            text,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Checked {
    pub problems: Vec<Finding>,
    pub warnings: Vec<Finding>,
}

pub struct Check<'a> {
    pub root: &'a Path,
    /// Where copies of the checked pages are, when those are what is checked.
    pub copies: Option<&'a Path>,
    pub policy: &'a Policy,
    pub policy_fault: Option<&'a str>,
    pub files: &'a Files,
    pub pages: &'a Pages,
}

/// Found problems, each with what it is about.
#[derive(Default)]
struct Found {
    all: Vec<(Finding, Vec<String>)>,
}

impl Found {
    fn at(&mut self, path: &str, text: impl std::fmt::Display) {
        let text = format!("{path}: {text}");
        self.add(Finding::plain(vec![path.to_owned()], text), Vec::new());
    }

    /// One that tells of more than the page at `path` ([`Finding::unread`]).
    fn beyond(&mut self, path: &str, text: impl std::fmt::Display) {
        let finding = Finding {
            paths: vec![path.to_owned()],
            text: format!("{path}: {text}"),
            unread: None,
        };
        self.add(finding, Vec::new());
    }

    /// `names` are the links it is about: deleting such a page counts as
    /// changing this.
    fn add(&mut self, finding: Finding, names: Vec<String>) {
        self.all.push((finding, names));
    }
}

impl Check<'_> {
    /// Everything, or with `scope` what involves the pages at those paths,
    /// deleted ones included.
    pub fn run(&self, scope: Option<&[String]>) -> Checked {
        let scope = scope.map(|paths| Scope::of(self, paths));
        // Nothing is found of the scope but in these; what else is found in
        // them is left out below.
        let pages: Vec<&Arc<Page>> = match &scope {
            None => self.pages.iter().collect(),
            Some(scope) => scope.pages(self.pages),
        };
        let mut found = Found::default();
        self.files_and_pages(&pages, scope.is_none(), &mut found);
        self.entries(scope.as_ref(), &mut found);
        self.links(&pages, &mut found);
        self.relations(&pages, &mut found);
        found.all.sort();
        let mut problems: Vec<Finding> = (found.all.into_iter())
            .filter(|(finding, names)| {
                (scope.as_ref()).is_none_or(|scope| scope.holds(&finding.paths, names))
            })
            .map(|(finding, _)| finding)
            .collect();
        let mut warnings = self.warnings(&pages, scope.as_ref());
        let first = |text| Finding::plain(vec![policy::FILE.to_owned()], text);
        if let Err(error) = retired_words(self.root, &self.policy.glossaries) {
            // Only search knows its words, so it stops nobody's commit.
            match scope.is_none() {
                true => problems.insert(0, first(error)),
                false => warnings.insert(0, first(error)),
            }
        }
        // Every other finding rests on this one, so it is never left out.
        if let Some(fault) = self.policy_fault {
            problems.insert(0, first(format!("{}: {fault}", policy::FILE)));
        }
        Checked { problems, warnings }
    }

    fn files_and_pages(&self, pages: &[&Arc<Page>], is_all: bool, found: &mut Found) {
        for (path, fault) in self.files.faults() {
            found.at(path, fault);
        }
        let shared = match is_all {
            true => self.pages.shared_slugs(),
            // Several of the pages may share one.
            false => (pages.iter().map(|page| page.slug.as_str()))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
        };
        for slug in shared {
            let mut paths: Vec<String> = (self.pages.of_slug(slug))
                .map(|page| page.path.clone())
                .collect();
            if paths.len() < 2 {
                continue;
            }
            paths.sort();
            let finding = Finding {
                text: format!("duplicate slug {slug}: {}", paths.join(", ")),
                unread: Some(format!("duplicate slug {slug}: another page has it")),
                paths,
            };
            found.add(finding, Vec::new());
        }
        let facets: HashSet<String> = self.facets().into_iter().collect();
        for page in pages {
            if let Some(fault) = &page.fault {
                found.at(&page.path, fault);
                continue;
            }
            if !page.expiry_errors.is_empty() {
                found.at(&page.path, page.expiry_errors.join("; "));
            }
            if !page.is_archived && !self.policy.is_inbox(&page.path) {
                self.page(page, &facets, found);
            }
        }
    }

    /// The facets the brain's list names; none where it has no list.
    pub fn facets(&self) -> Vec<String> {
        (self.policy.facets.as_ref())
            .and_then(|file| fs::read_to_string(self.root.join(file)).ok())
            .map_or_else(Vec::new, |text| policy::facets(&text))
    }

    fn page(&self, page: &Page, facets: &HashSet<String>, found: &mut Found) {
        let policy = self.policy;
        let mut wrong = |text: String| found.at(&page.path, text);
        let how_record = || match policy.collection(&page.collection) {
            Some(collection) if collection.records => format!("in {}/", page.collection),
            _ => format!("kind {}", page.kind),
        };
        if !page.entity.is_empty() {
            if let Some(known) = &policy.entities
                && !known.contains(&page.entity)
            {
                let known = known.join(", ");
                wrong(format!("entity '{}' is not one of {known}", page.entity));
            }
            if page.is_record(policy) {
                wrong(format!(
                    "a record ({}) never declares an Entity; declare it on the maintained page \
                     about it",
                    how_record()
                ));
            }
        }
        let retired = (policy.retired.iter()).find(|(folder, _)| is_inside(&page.path, folder));
        if let Some((folder, instead)) = retired {
            wrong(format!("{folder}/ is retired; {instead}"));
        }
        let kind = policy
            .kinds
            .as_ref()
            .and_then(|kinds| kinds.get(&page.kind));
        let home = match kind.and_then(|kind| kind.home.as_ref()) {
            Some(home) => Some((home, format!("kind {}", page.kind))),
            None => (policy.origins.get(&page.origin))
                .map(|home| (home, format!("origin {}", page.origin))),
        };
        if let Some((home, why)) = home
            && *home != page.collection
        {
            wrong(format!("an original record ({why}) belongs in {home}/"));
        }
        if !page.errors.is_empty() {
            wrong(page.errors.join("; "));
        }
        let collection = policy.collection(&page.collection);
        if collection.is_some_and(|known| known.loose) {
            return;
        }
        if let Some(kinds) = &policy.kinds
            && kind.is_none()
        {
            let known = kinds.keys().cloned().collect::<Vec<_>>().join(", ");
            wrong(format!("kind '{}' is not one of {known}", page.kind));
        }
        if let Some(only) = collection.and_then(|known| known.kind.as_ref())
            && *only != page.kind
        {
            wrong(format!(
                "a page of {}/ must be kind {only}",
                page.collection
            ));
        }
        let is_todo = (page.summary.strip_prefix("TODO")).is_some_and(|rest| {
            !rest.starts_with(|next: char| next.is_alphanumeric() || next == '_')
        });
        if policy.summaries && (page.summary.is_empty() || is_todo) {
            wrong("missing summary".into());
        }
        if let Some(file) = &policy.facets
            && !facets.is_empty()
        {
            let file = file.rsplit('/').next().unwrap_or(file);
            for facet in page.facets.iter().filter(|facet| !facets.contains(*facet)) {
                wrong(format!("facet '{facet}' is not in {file}"));
            }
        }
    }

    /// In a collection that asks for it, every folder is entered through the
    /// page of its name.
    fn entries(&self, scope: Option<&Scope>, found: &mut Found) {
        let collections = self.policy.collections.iter().flatten();
        for (name, kind) in
            collections.filter_map(|(name, known)| Some((name, known.entry.as_ref()?)))
        {
            let folder = |path: &str| {
                let inside = path.strip_prefix(name.as_str())?.strip_prefix('/')?;
                Some(inside.split_once('/')?.0.to_owned())
            };
            let folders: BTreeSet<String> = match scope {
                None => (self.pages.inside(name))
                    .filter_map(|page| folder(&page.path))
                    .collect(),
                // An archived page may be what a folder is entered through.
                Some(scope) => (scope.paths.iter())
                    .filter_map(|path| {
                        let was = path.strip_prefix(self.policy.archive.as_str());
                        folder(was.and_then(|was| was.strip_prefix('/')).unwrap_or(path))
                    })
                    .collect(),
            };
            for folder in folders {
                let paths: Vec<String> = (self.pages.inside(&format!("{name}/{folder}")))
                    .filter(|page| !self.policy.is_inbox(&page.path))
                    .map(|page| page.path.clone())
                    .collect();
                if paths.is_empty() {
                    continue;
                }
                let entry = format!("{name}/{folder}/{folder}.md");
                // Its other pages may hold after the entry itself expired.
                let archived = || {
                    let path = format!("{}/{entry}", self.policy.archive);
                    self.pages.at(&path).filter(|page| {
                        page.expired_on.is_some()
                            && page
                                .expired_from
                                .as_ref()
                                .is_some_and(|from| *from == entry)
                    })
                };
                match self.pages.at(&entry).or_else(archived) {
                    None => {
                        let text = format!("{name}/{folder}/ has no {kind} page {folder}.md");
                        found.add(Finding::plain(paths, text), Vec::new());
                    }
                    Some(page) if page.kind != *kind && page.fault.is_none() => found.at(
                        &page.path,
                        format!("a folder's own page must be kind {kind}"),
                    ),
                    Some(_) => {}
                }
            }
        }
    }

    fn links(&self, pages: &[&Arc<Page>], found: &mut Found) {
        // An archived page may link what is gone, and one nobody has placed
        // what does not exist yet.
        let pages =
            (pages.iter()).filter(|page| !page.is_archived && !self.policy.is_inbox(&page.path));
        for page in pages {
            for link in &page.links {
                let Err(slugs) = self.pages.named(link) else {
                    continue;
                };
                let text = format!("broken link [[{link}]] in {}", page.path);
                let paths = vec![page.path.clone()];
                let finding = match slugs.is_empty() {
                    true => Finding::plain(paths, text),
                    false => Finding {
                        paths,
                        unread: Some(format!("{text}: {}", ambiguous_unread(&slugs))),
                        text: format!("{text}: {}", ambiguous(&slugs)),
                    },
                };
                found.add(finding, vec![link.clone()]);
            }
        }
    }

    fn relations(&self, pages: &[&Arc<Page>], found: &mut Found) {
        let mut seen = HashSet::new();
        for edge in pages.iter().flat_map(|page| self.pages.edges_of(page)) {
            let (holder, name) = (&edge.from, edge.relation.name());
            let field = format!("{}: {name} [[{}]]", holder.path, edge.target);
            let mut add = |text: String, unread: String| {
                let names = std::iter::once(&edge.target).chain(&edge.to);
                let finding = Finding {
                    paths: vec![holder.path.clone()],
                    text: format!("{field}{text}"),
                    unread: Some(format!("{field}{unread}")),
                };
                found.add(finding, names.cloned().collect());
            };
            let target = (edge.to.clone()).unwrap_or_else(|| edge.target.to_lowercase());
            if !seen.insert((holder.path.clone(), edge.relation, target)) {
                let mut wrong = |text: String| add(text.clone(), text);
                wrong(format!(" is named twice in {name}"));
            }
            let Some(target) = edge.to.as_ref().and_then(|to| self.pages.slug(to)) else {
                match edge.candidates.as_slice() {
                    [] => add(" names no page".into(), " names no page".into()),
                    slugs => add(
                        format!(" is {}", ambiguous(slugs)),
                        format!(" is {}", ambiguous_unread(slugs)),
                    ),
                }
                continue;
            };
            let mut wrong = |text: String| add(text.clone(), text);
            if target.slug == holder.slug {
                wrong(" names the page itself".into());
            } else if target.fault.is_none()
                && let Some(fault) = self.misfit(&edge, target)
            {
                wrong(format!(": {fault}"));
            }
        }
    }

    /// Why this relationship cannot hold between these two pages.
    fn misfit(&self, edge: &Edge, target: &Page) -> Option<String> {
        let holder = &edge.from;
        let is_record = |page: &Page| page.is_record(self.policy);
        let records = self.policy.knows_records();
        match edge.relation {
            Relation::About | Relation::PartOf if target.entity.is_empty() => {
                Some("the target must declare an Entity (entity: <type>)".into())
            }
            Relation::Supports | Relation::Contradicts if records && !is_record(holder) => {
                Some(format!(
                    "only a Record ({}) holds {}",
                    self.what_records_are(),
                    edge.relation.name()
                ))
            }
            Relation::Supports | Relation::Contradicts if records && is_record(target) => {
                Some(format!(
                    "{} names a maintained page, not a Record",
                    edge.relation.name()
                ))
            }
            Relation::Supersedes if is_record(holder) != is_record(target) => {
                Some("a Record supersedes a Record and a maintained page a maintained page".into())
            }
            Relation::SameAs if holder.entity.is_empty() => {
                Some("only a page that declares an Entity holds same_as".into())
            }
            Relation::SameAs if target.entity != holder.entity => Some(format!(
                "the target must declare an Entity of the same type ({})",
                holder.entity
            )),
            _ => None,
        }
    }

    fn what_records_are(&self) -> String {
        let collections = (self.policy.collections.iter().flatten())
            .filter(|(_, known)| known.records)
            .map(|(name, _)| format!("in {name}/"));
        let kinds = (self.policy.kinds.iter().flatten())
            .filter(|(_, known)| known.record)
            .map(|(name, _)| format!("kind {name}"));
        collections.chain(kinds).collect::<Vec<_>>().join(", ")
    }

    fn warnings(&self, pages: &[&Arc<Page>], scope: Option<&Scope>) -> Vec<Finding> {
        let is_asked = |path: &str| scope.is_none_or(|scope| scope.paths.contains(path));
        let mut found = Found::default();
        for path in self.files.strays().filter(|path| is_asked(path)) {
            let mut parts = path.split('/');
            let (name, folder) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            let only = (self
                .policy
                .collection(name)
                .and_then(|known| known.only.as_ref()))
            .map_or_else(String::new, |only| only.replace("{folder}", folder));
            found.at(
                path,
                format!(
                    "no reader finds it: the one page of {name}/{folder}/ is {only}; fold it into \
                     that page or move it to another collection"
                ),
            );
        }
        let day = today();
        for page in pages {
            if is_asked(&page.path) {
                self.shared_names(page, &mut found);
            }
            if page.is_archived || page.fault.is_some() || !is_asked(&page.path) {
                continue;
            }
            let archive = &self.policy.archive;
            if let Some(until) = page.expires.as_ref().filter(|until| **until < day) {
                let text = format!("expired {until}; renew it or move it to {archive}/");
                found.at(&page.path, text);
            }
            for part in page.parts.iter().filter(|part| part.until < day) {
                let line = part.line - page.front_lines + 1;
                let text = format!(
                    "body line {line} expired {}; renew it or move it to {archive}/",
                    part.until
                );
                found.at(&page.path, text);
            }
            self.citations(page, scope.is_some(), &mut found);
        }
        found.all.sort();
        found.all.into_iter().map(|(finding, _)| finding).collect()
    }

    /// Two Entities of one type under one name are to be merged, or joined
    /// with same_as. Different types may share a name.
    fn shared_names(&self, page: &Page, found: &mut Found) {
        let entity = &page.entity;
        if entity.is_empty() || page.is_archived || self.policy.is_inbox(&page.path) {
            return;
        }
        let mut same = None;
        for name in page.names() {
            let mut others = self.pages.entities_named(entity, &name);
            others.retain(|other| other.path != page.path);
            if others.is_empty() {
                continue;
            }
            let same = same.get_or_insert_with(|| {
                let to = self.pages.edges_from(&page.slug).into_iter();
                let to = to.filter(|edge| edge.relation == Relation::SameAs);
                let from = self.pages.edges_to(&page.slug).into_iter();
                let from = from.filter(|edge| edge.relation == Relation::SameAs);
                (to.filter_map(|edge| edge.to))
                    .chain(from.map(|edge| edge.from.slug.clone()))
                    .collect::<HashSet<String>>()
            });
            let others: Vec<&str> = (others.iter())
                .filter(|other| !same.contains(&other.slug))
                .map(|other| other.path.as_str())
                .collect();
            if !others.is_empty() {
                let others = others.join(", ");
                let text = format!("declares a {entity} named \"{name}\", as does {others}");
                found.beyond(&page.path, text);
            }
        }
    }

    /// Whether a page of `slug` holds what others cite.
    fn is_source(&self, slug: &str) -> bool {
        let kinds = self.policy.kinds.as_ref();
        self.pages.of_slug(slug).any(|page| {
            (kinds.and_then(|kinds| kinds.get(&page.kind))).is_some_and(|kind| kind.source)
        })
    }

    /// Links broken over lines, links to files of this machine that are not
    /// there, and, for pages being changed, new references to files that get
    /// deleted. A Record keeps the paths it was written with, and is read only
    /// when it is being changed.
    fn citations(&self, page: &Page, is_change: bool, found: &mut Found) {
        let policy = self.policy;
        let is_kept = (policy.collection(&page.collection)).is_some_and(|known| known.records);
        let volatile = policy.is_volatile.as_ref().filter(|_| is_change);
        if policy.is_inbox(&page.path) || is_kept && !is_change {
            return;
        }
        // One that is gone by now is the next check's to tell of.
        let Ok((_, bytes)) = pages::read(&self.copies.unwrap_or(self.root).join(&page.path)) else {
            return;
        };
        let text = String::from_utf8_lossy(&bytes);
        let body = split(&text).body;
        for line in broken_over_lines(body) {
            let line = line + 1;
            found.at(
                &page.path,
                format!("body line {line} has a link broken over lines; write it on one line"),
            );
        }
        if is_kept {
            return;
        }
        if let Some(volatile) = volatile {
            for reference in self.unquoted(&page.path, body, volatile) {
                found.at(
                    &page.path,
                    format!(
                        "cites {reference} with nothing quoted; quote the lines the claim rests \
                         on, or keep the file as a source"
                    ),
                );
            }
        }
        for why in missing(body, &policy.host_links) {
            found.beyond(&page.path, format!("links {why}"));
        }
    }

    /// References `body` adds to files that get deleted, in paragraphs that
    /// neither quote nor link a source.
    fn unquoted(&self, path: &str, body: &str, volatile: &Regex) -> Vec<String> {
        let quoted = Regex::new(r#"(?:^|\n)\s*>|"[^"]{15,400}"|“[^”]{15,400}”"#).unwrap();
        let committed = || committed_text(self.root, path);
        unbacked(body, volatile, committed, |near| {
            quoted.is_match(&without_code(near))
                || (links(near, path).iter())
                    .any(|link| (self.pages.named(link)).is_ok_and(|slug| self.is_source(&slug)))
        })
    }
}

/// What `volatile` finds in `body` and not in the `committed` text, each once,
/// in paragraphs that are not backed. `is_backed` reads a whole paragraph, so
/// it is asked once for each, however many references that has.
fn unbacked(
    body: &str,
    volatile: &Regex,
    committed: impl FnOnce() -> String,
    mut is_backed: impl FnMut(&str) -> bool,
) -> Vec<String> {
    let list = Regex::new(r"^\s*(?:>|[-*]\s|\d+\.\s)").unwrap();
    let gap = Regex::new(r"\n\s*\n").unwrap();
    let paragraphs: Vec<&str> = gap.split(body).collect();
    // A pattern may match between two letters, which is no file.
    let references = |text| (volatile.find_iter(text)).filter(|found| !found.is_empty());
    // Looked up only when a page cites such a file at all.
    if !(paragraphs.iter()).any(|paragraph| references(paragraph).next().is_some()) {
        return Vec::new();
    }
    let committed = committed();
    let mut known: HashSet<&str> = references(&committed).map(|it| it.as_str()).collect();
    let mut found: Vec<String> = Vec::new();
    for (at, paragraph) in paragraphs.iter().enumerate() {
        let mut new = (references(paragraph).map(|it| it.as_str()))
            .filter(|reference| !known.contains(reference))
            .peekable();
        if new.peek().is_none() {
            continue;
        }
        // The quote may follow: as a block quote, or per list item.
        let near = match paragraphs.get(at + 1).filter(|next| list.is_match(next)) {
            Some(next) => Cow::Owned(format!("{paragraph}\n\n{next}")),
            None => Cow::Borrowed(*paragraph),
        };
        if is_backed(&near) {
            continue;
        }
        let new: Vec<&str> = new.collect();
        for reference in new {
            if known.insert(reference) {
                found.push(reference.to_owned());
            }
        }
    }
    found
}

/// [`ambiguous`] for whoever may not read the brain ([`Finding::unread`]).
fn ambiguous_unread(slugs: &[String]) -> String {
    format!("an alias of {} pages; name one by slug", slugs.len())
}

fn ambiguous(slugs: &[String]) -> String {
    format!(
        "an alias of {} pages ({}); name one by slug",
        slugs.len(),
        slugs.join(", ")
    )
}

/// The files under `folders` that `body` links to and that are not there or
/// cannot be looked at, each with which it is.
fn missing(body: &str, folders: &[String]) -> Vec<String> {
    let mut missing: Vec<String> = Vec::new();
    let mut known = HashSet::new();
    for (_, target) in host_links(&without_code(body), folders) {
        let why = match gone(&target) {
            Ok(None) => continue,
            Ok(Some(file)) => format!("{file}, which does not exist"),
            Err(why) => why,
        };
        if known.insert(why.clone()) {
            missing.push(why);
        }
    }
    missing
}

/// What `text`, without its code, links to under `folders`, as it is written
/// but for its part, each after the byte its link is at.
pub(crate) fn host_links(text: &str, folders: &[String]) -> Vec<(usize, String)> {
    // Most texts have none, and the pattern takes longer to make than to use.
    if !folders.iter().any(|folder| text.contains(folder.as_str())) {
        return Vec::new();
    }
    // A link that `..` leads out of them asks after a file nobody named here.
    let is_within = |target: &str| {
        let file = without_dots(Path::new(target));
        folders.iter().any(|folder| file.starts_with(folder))
    };
    let escaped: Vec<String> = folders.iter().map(|folder| regex::escape(folder)).collect();
    let escaped = escaped.join("|");
    let link = format!(r"\]\((?:<((?:{escaped})/[^>\n]*)>|((?:{escaped})/[^)\s]*))\)");
    let link = Regex::new(&link).expect("escaped folders make a pattern");
    let found = link.captures_iter(text);
    let targets = found.filter_map(|found| found.get(1).or(found.get(2)));
    let targets = targets.filter(|target| !target.as_str().contains(CODE));
    (targets.filter_map(|target| Some((target.start(), target.as_str().split('#').next()?))))
        .map(|(at, target)| (at, decoded(target).into_owned()))
        .filter(|(_, target)| is_within(target))
        .collect()
}

/// The file that `target` names, when it is not there; or that it could not
/// be looked at, and why.
pub(crate) fn gone(target: &str) -> Result<Option<String>, String> {
    static LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r":\d+(?:[-:]\d+)?$").unwrap());
    // `file:12` names a line of the file.
    let file = LINE.replace(target, "").into_owned();
    for path in [target, &file] {
        // The path [`host_links`] let through: the system would follow a
        // linked folder before a `..` after it, and look elsewhere.
        match std::fs::metadata(without_dots(Path::new(path))) {
            Ok(_) => return Ok(None),
            Err(error) if is_gone(&error) => {}
            Err(error) => return Err(format!("{file}, which could not be looked at: {error}")),
        }
    }
    Ok(Some(file))
}

/// `path` as its own words read, with no `..` left in it.
fn without_dots(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                plain.pop();
            }
            Component::CurDir => {}
            part => plain.push(part),
        }
    }
    plain
}

/// The page at `path` as last committed; empty where it never was.
fn committed_text(root: &Path, path: &str) -> String {
    let shown = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["show", &format!("HEAD:./{path}")])
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match shown {
        Ok(shown) if shown.status.success() => String::from_utf8_lossy(&shown.stdout).into_owned(),
        _ => String::new(),
    }
}

/// The pages a change touches, and the names only its deleted pages had.
struct Scope {
    paths: BTreeSet<String>,
    names: HashSet<String>,
}

impl Scope {
    fn of(check: &Check, paths: &[String]) -> Scope {
        let mut names = HashSet::new();
        for path in paths.iter().filter(|path| check.pages.at(path).is_none()) {
            names.insert(page::slug(path, check.policy).to_lowercase());
            if path.ends_with(".md") && !top(path).is_empty() {
                let text = committed_text(check.root, path);
                let was = Page::read(path, &text, check.policy);
                names.extend(was.aliases.iter().map(|alias| alias.trim().to_lowercase()));
            }
        }
        Scope {
            paths: paths.iter().cloned().collect(),
            names,
        }
    }

    /// The pages that something of this can be found in.
    fn pages<'a>(&self, pages: &'a Pages) -> Vec<&'a Arc<Page>> {
        let at = self.paths.iter().filter_map(|path| pages.at(path));
        let naming = self.names.iter().flat_map(|name| pages.naming(name));
        let found: BTreeMap<&str, &Arc<Page>> = (at.chain(naming))
            .map(|page| (page.path.as_str(), page))
            .collect();
        found.into_values().collect()
    }

    fn holds(&self, paths: &[String], names: &[String]) -> bool {
        paths.iter().any(|path| self.paths.contains(path))
            || (names.iter()).any(|name| self.names.contains(&name.to_lowercase()))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A linked folder and a `..` after it lead to where the link's words
    /// say, not on from the folder it stands for (ahjo-nfg8).
    #[test]
    fn a_paragraph_is_read_once_however_many_files_it_cites() {
        let volatile = Regex::new(r"~/\.codex/sessions/\S+").unwrap();
        let mut long = String::new();
        let mut cited = 0;
        while long.len() < 512 * 1024 {
            long.push_str(&format!("~/.codex/sessions/{cited} "));
            cited += 1;
        }
        let body = format!("None here.\n\n{long}\n\nAgain ~/.codex/sessions/1 alone.\n");
        let known = || "~/.codex/sessions/0".to_owned();
        let mut read = Vec::new();
        let found = unbacked(&body, &volatile, known, |near| {
            read.push(near.len());
            false
        });
        assert_eq!(found.len(), cited - 1, "each but the one that was there");
        assert_eq!(read, [long.len()]);

        // One that a paragraph backs is still told of where another does not.
        let body = "Said in ~/.codex/sessions/2.\n\n> so\n\nBare ~/.codex/sessions/2.\n";
        let found = unbacked(body, &volatile, known, |near| near.contains("> so"));
        assert_eq!(found, ["~/.codex/sessions/2."]);
        let none = || panic!("no file is cited");
        assert!(unbacked("Words.\n", &volatile, none, |_| false).is_empty());
    }

    #[test]
    fn a_link_is_looked_up_where_its_words_lead() {
        let home = tempfile::tempdir().unwrap();
        let at = |name: &str| home.path().join(name);
        for folder in ["shared", "own/deep"] {
            std::fs::create_dir_all(at(folder)).unwrap();
        }
        for file in ["shared/here.md", "own/secret.md"] {
            std::fs::write(at(file), "").unwrap();
        }
        std::os::unix::fs::symlink(at("own/deep"), at("shared/out")).unwrap();
        let shared = at("shared").display().to_string();
        let text = format!("[a]({shared}/out/../here.md) [b]({shared}/out/../secret.md)");
        let told = format!("{shared}/out/../secret.md, which does not exist");
        assert_eq!(missing(&text, &[shared]), [told]);
    }
}
