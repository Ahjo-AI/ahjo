//! Ahjo Brain's pages. [`Brain`] is the whole interface: open a folder of
//! Markdown, show a page with what it names and what names it, and check the
//! lot. How a page is written, which folders hold pages and what a link
//! means are decided here, and no caller reads a file of the brain.
//!
//! The files are the truth and anyone may edit them at any time, so every
//! answer first follows what changed. What a brain asks of its pages is its
//! own ([`policy`]), never this program's.

mod check;
mod expiry;
mod front;
mod links;
mod page;
mod pages;
mod policy;
mod relation;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ahjo_core::Error;

use check::Check;
pub use check::{Checked, Finding};
pub use expiry::Part;
pub use page::Page;
use pages::{Files, Pages};
use policy::Policy;
pub use relation::Relation;

/// A brain's folder, open for reading.
pub struct Brain {
    root: PathBuf,
    now: Mutex<Arc<Moment>>,
}

/// The brain as its files stood at one moment.
#[derive(Default)]
struct Moment {
    /// The policy file's text, as last seen.
    policy_text: String,
    policy: Arc<Policy>,
    /// What is wrong with it. `policy` is the last one that read.
    policy_fault: Option<String>,
    files: Files,
    pages: Pages,
}

/// A page with what it names and what names it.
pub struct Shown {
    pub page: Arc<Page>,
    /// Its file, on this machine.
    pub file: PathBuf,
    /// The whole file.
    pub text: String,
    /// The paths of every page the name means, when that is several.
    pub others: Vec<String>,
    /// Pages that say they replace it.
    pub superseded_by: Vec<Arc<Page>>,
    /// Its relationships, then those that name it, each as it reads from
    /// here.
    pub relations: Vec<(&'static str, Link)>,
    pub links: Vec<Link>,
    /// Pages whose text links here, but for those it links to itself.
    pub linked_from: Vec<Arc<Page>>,
}

/// A link's target as written, and the page it means.
pub struct Link {
    pub target: String,
    pub page: Option<Arc<Page>>,
}

/// One step through the typed relationships.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// The slug and the path of the page that holds it.
    pub from: String,
    pub path: String,
    pub relation: Relation,
    pub to: String,
    /// 1 from the page itself, 2 from a page next to it.
    pub depth: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// The relationships a page holds.
    Out,
    /// Those that name it.
    In,
    Both,
}

/// A declared Entity, and the pages that link to it by any of its names.
pub struct Entity {
    pub page: Arc<Page>,
    pub file: PathBuf,
    /// Its names but for its slug, in lowercase.
    pub names: Vec<String>,
    pub linked_from: Vec<Arc<Page>>,
}

impl Brain {
    /// Opens the brain in the folder `root`, which may be empty.
    pub fn open(root: &Path) -> Result<Brain, Error> {
        let brain = Brain {
            root: root.to_owned(),
            now: Mutex::default(),
        };
        brain.now()?;
        Ok(brain)
    }

    /// The brain as its files stand now.
    fn now(&self) -> Result<Arc<Moment>, Error> {
        let mut held = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        let before = held.clone();
        let file = self.root.join(policy::FILE);
        let (text, read) = match std::fs::read_to_string(&file) {
            Ok(text) if text == before.policy_text => (text, None),
            Ok(text) => {
                let read = Policy::read(&text);
                (text, Some(read))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let is_gone = !before.policy_text.is_empty() || before.policy_fault.is_some();
                (String::new(), is_gone.then(|| Ok(Policy::default())))
            }
            Err(error) => (String::new(), Some(Err(error.to_string()))),
        };
        let (policy, policy_fault, is_other) = match read {
            None => (before.policy.clone(), before.policy_fault.clone(), false),
            Some(Ok(policy)) => (Arc::new(policy), None, true),
            Some(Err(fault)) => (before.policy.clone(), Some(fault), false),
        };
        let nothing = Files::default();
        let known = if is_other { &nothing } else { &before.files };
        let (files, is_changed) = known.follow(&self.root, &policy)?;
        if !is_changed
            && !is_other
            && text == before.policy_text
            && policy_fault == before.policy_fault
        {
            return Ok(before);
        }
        let now = Arc::new(Moment {
            pages: Pages::of(&files, &policy),
            policy_text: text,
            policy,
            policy_fault,
            files,
        });
        *held = now.clone();
        Ok(now)
    }

    /// The page `name` means, with its text, and the brain as it was when
    /// the page read so.
    fn text(&self, name: &str) -> Result<(Arc<Moment>, Arc<Page>, String), Error> {
        let unreadable = |page: &Page, why: &str| {
            let file = self.root.join(&page.path);
            Error::new("unreadable_page", format!("{} {why}", file.display()))
        };
        let mut tries = 0;
        loop {
            let now = self.now()?;
            let meant = now.pages.meant(name);
            let page = (*meant.first().ok_or_else(|| no_page(name))?).clone();
            if let Some(fault) = &page.fault {
                return Err(unreadable(&page, fault));
            }
            let text = pages::read(&self.root.join(&page.path))
                .ok()
                .and_then(|(_, bytes)| String::from_utf8(bytes).ok())
                .filter(|text| Page::read(&page.path, text, &now.policy) == *page);
            if let Some(text) = text {
                return Ok((now, page, text));
            }
            // Written between the two reads: what it names may be another's.
            tries += 1;
            if tries == 5 {
                return Err(unreadable(&page, "keeps changing; try again"));
            }
        }
    }

    /// The page `name` means: a slug, a path, a title or an alias.
    pub fn show(&self, name: &str) -> Result<Shown, Error> {
        let (now, page, text) = self.text(name)?;
        let pages = &now.pages;
        let meant = pages.meant(name);
        let file = self.root.join(&page.path);

        let link = |target: &String| Link {
            target: target.clone(),
            page: pages.linked(target).cloned(),
        };
        let held = (pages.edges().iter())
            .filter(|edge| edge.from.slug == page.slug)
            .map(|edge| (edge.relation.name(), link(&edge.target)));
        let naming: Vec<_> = (pages.edges().iter())
            .filter(|edge| edge.to.as_ref() == Some(&page.slug) && edge.from.slug != page.slug)
            .collect();
        let from = |page: &Arc<Page>| Link {
            target: page.slug.clone(),
            page: Some(page.clone()),
        };
        let links: Vec<Link> = page.links.iter().map(link).collect();
        let linked: HashSet<&str> = (links.iter())
            .filter_map(|link| Some(link.page.as_ref()?.slug.as_str()))
            .collect();
        Ok(Shown {
            others: match meant.len() {
                1 => Vec::new(),
                _ => meant.iter().map(|page| page.path.clone()).collect(),
            },
            superseded_by: (naming.iter())
                .filter(|edge| edge.relation == Relation::Supersedes)
                .map(|edge| edge.from.clone())
                .collect(),
            relations: held
                .chain((naming.iter()).map(|edge| (edge.relation.inverse(), from(&edge.from))))
                .collect(),
            linked_from: (pages.linking_to(&page.slug))
                .filter(|other| !linked.contains(other.slug.as_str()) && other.path != page.path)
                .cloned()
                .collect(),
            links,
            page,
            file,
            text,
        })
    }

    /// The slug of the page `name` means, and the relationships within
    /// `hops` steps of it.
    pub fn relations(
        &self,
        name: &str,
        direction: Direction,
        hops: u8,
    ) -> Result<(String, Vec<Step>), Error> {
        let now = self.now()?;
        let meant = now.pages.meant(name);
        let slug = meant.first().ok_or_else(|| no_page(name))?.slug.clone();
        // Each page's relationships, from both of its ends.
        let mut ends: BTreeMap<&str, Vec<(usize, &str)>> = BTreeMap::new();
        let edges = now.pages.edges();
        for (at, edge) in edges.iter().enumerate() {
            let from = edge.from.slug.as_str();
            let Some(to) = edge.to.as_deref().filter(|to| *to != from) else {
                continue;
            };
            if direction != Direction::In {
                ends.entry(from).or_default().push((at, to));
            }
            if direction != Direction::Out {
                ends.entry(to).or_default().push((at, from));
            }
        }
        let (mut steps, mut taken) = (Vec::new(), HashSet::new());
        let mut visited: HashSet<&str> = HashSet::from([slug.as_str()]);
        let mut frontier = vec![slug.as_str()];
        for depth in 1..=hops {
            let mut next = Vec::new();
            for at in frontier {
                for (edge, other) in ends.get(at).into_iter().flatten() {
                    let found = &edges[*edge];
                    let to = found.to.clone().unwrap_or_default();
                    if !taken.insert((&found.from.path, found.relation, to.clone())) {
                        continue;
                    }
                    steps.push(Step {
                        from: found.from.slug.clone(),
                        path: found.from.path.clone(),
                        relation: found.relation,
                        to,
                        depth,
                    });
                    if visited.insert(other) {
                        next.push(*other);
                    }
                }
            }
            frontier = next;
        }
        Ok((slug, steps))
    }

    /// Pages that declare an Entity, of type `kind` if one is named.
    pub fn entities(&self, kind: Option<&str>) -> Result<Vec<Arc<Page>>, Error> {
        let now = self.now()?;
        Ok(of_type(&now, kind)?.cloned().collect())
    }

    /// The Entities called `name`: more than one when the name is shared.
    pub fn entity(&self, name: &str, kind: Option<&str>) -> Result<Vec<Entity>, Error> {
        let now = self.now()?;
        let all: Vec<_> = of_type(&now, kind)?.collect();
        let slug = links::slug_of_name(name);
        let by_slug: Vec<_> = all.iter().filter(|page| page.slug == slug).collect();
        let found = match by_slug.is_empty() {
            false => by_slug,
            true => {
                let name = name.trim().to_lowercase();
                (all.iter())
                    .filter(|page| page.names().contains(&name))
                    .collect()
            }
        };
        Ok((found.into_iter())
            .map(|page| {
                let names = page.names();
                // A name that is another page's slug means that page.
                let is_named = |target: &String| {
                    names.contains(&target.to_lowercase())
                        && (now.pages.of_slug(target)).all(|meant| meant.slug == page.slug)
                };
                let linked_from: BTreeMap<&str, &Arc<Page>> = (now.pages.iter())
                    .filter(|other| {
                        let mut targets = other
                            .links
                            .iter()
                            .chain((other.relations.iter()).map(|(_, target)| target));
                        other.slug != page.slug && targets.any(is_named)
                    })
                    .map(|other| (other.slug.as_str(), other))
                    .collect();
                Entity {
                    file: self.root.join(&page.path),
                    linked_from: linked_from.into_values().cloned().collect(),
                    names: (names.into_iter())
                        .filter(|name| *name != page.slug)
                        .collect(),
                    page: (*page).clone(),
                }
            })
            .collect())
    }

    /// The brain's pages by facet, with their summaries, as Markdown; those
    /// of one `facet` if one is named.
    pub fn map(&self, facet: Option<&str>) -> Result<String, Error> {
        let now = self.now()?;
        let day = expiry::today();
        let mut groups: BTreeMap<&str, Vec<&Page>> = BTreeMap::new();
        for page in now.pages.iter() {
            if page.is_archived
                || page.fault.is_some()
                || page.expires.as_ref().is_some_and(|until| *until < day)
                || (now.policy.map.as_ref()).is_some_and(|kind| *kind != page.kind)
            {
                continue;
            }
            let of: BTreeSet<&str> = page.facets.iter().map(String::as_str).collect();
            match facet {
                Some(facet) if of.contains(facet) => groups.entry(facet).or_default().push(page),
                Some(_) => {}
                None if of.is_empty() => groups.entry("unfaceted").or_default().push(page),
                None => {
                    for facet in of {
                        groups.entry(facet).or_default().push(page);
                    }
                }
            }
        }
        let listed = now.check(&self.root).facets();
        let mut order: Vec<&str> = (listed.iter().map(String::as_str))
            .filter(|facet| groups.contains_key(facet))
            .collect();
        order.extend(
            groups
                .keys()
                .filter(|facet| !listed.iter().any(|f| f == *facet)),
        );

        let title = facet.map_or_else(String::new, |facet| format!(": {facet}"));
        let what = now.policy.map.as_deref().unwrap_or("page");
        let mut lines = vec![
            format!("# Brain map{title}"),
            String::new(),
            format!(
                "Generated by `brain map --write`; do not edit. Every {what} with its summary. \
                 Open a {what} with `brain show <slug>`; search everything with \
                 `brain search <words>`."
            ),
            String::new(),
        ];
        for facet in order {
            lines.extend([format!("## {facet}"), String::new()]);
            for page in &groups[facet] {
                let said = match page.summary.as_str() {
                    "" => &page.title,
                    summary => summary,
                };
                lines.push(format!("- [[{}]] — {said}", page.slug));
            }
            lines.push(String::new());
        }
        Ok(lines.join("\n"))
    }

    /// What is wrong in the brain; with `paths`, what involves those pages,
    /// deleted ones included.
    pub fn check(&self, paths: Option<&[String]>) -> Result<Checked, Error> {
        Ok(self.now()?.check(&self.root).run(paths))
    }
}

impl Moment {
    fn check<'a>(&'a self, root: &'a Path) -> Check<'a> {
        Check {
            root,
            policy: &self.policy,
            policy_fault: self.policy_fault.as_deref(),
            files: &self.files,
            pages: &self.pages,
        }
    }
}

fn no_page(name: &str) -> Error {
    Error::new("unknown_page", format!("no page \"{name}\""))
}

fn of_type<'a>(
    now: &'a Moment,
    kind: Option<&'a str>,
) -> Result<impl Iterator<Item = &'a Arc<Page>>, Error> {
    if let (Some(kind), Some(known)) = (kind, &now.policy.entities)
        && !known.iter().any(|known| known == kind)
    {
        let message = format!(
            "an Entity's type is one of {}, not {kind}",
            known.join(", ")
        );
        return Err(Error::new("bad_request", message));
    }
    let all = now.pages.entities(&now.policy).into_iter();
    Ok(all.filter(move |page| kind.is_none_or(|kind| page.entity == kind)))
}
