//! Ahjo Brain's pages. [`Brain`] is the whole interface: open a folder of
//! Markdown, show a page with what it names and what names it, search them
//! all and check the lot. How a page is written, which folders hold pages and what a link
//! means are decided here, and no caller reads or writes a file of the brain.
//!
//! The files are the truth and anyone may edit them at any time, so every
//! answer first follows what changed; a search alone answers from an index,
//! which a thread keeps as the files are. A commit is made of copies, beside
//! whoever else writes there ([`commits`]).
//!
//! No program can stop an editor that has a page open from saving into the
//! file that was there. So when the brain itself writes, moves or deletes a
//! page ([`writes`]) the old file is moved aside, not removed, and such a late
//! save is kept in it and shown until the user takes or discards it. What a brain asks of its pages is its
//! own ([`policy`]), never this program's.

mod changed;
mod changes;
mod check;
mod commits;
mod expiry;
mod folder;
mod follow;
mod front;
mod inbox;
mod index;
mod instructions;
mod links;
mod meaning;
mod memory;
mod model;
mod page;
mod pages;
mod past;
mod policy;
mod quote;
mod relation;
mod remote;
mod said;
mod search;
mod signs;
mod sources;
pub mod taking_out;
mod tend;
mod vectors;
mod watch;
mod writes;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ahjo_core::Error;

pub use changed::{ChangedPage, ChangedWords};
pub use changes::{Changed, Changes, Mark};
pub use check::{Checked, Finding};
pub use commits::git::make as make_repository;
pub use commits::{Cleared, Kept, Settle, Stopped, replace};
use commits::{Made, Turn};
pub use expiry::Part;
use folder::{Folder, Moment};
use follow::Follower;
pub use inbox::{By, Document, signer};
use index::Index;
pub use instructions::{Act, Given, Instruction, Proposal, Standing, one_line};
use meaning::Meaning;
pub use meaning::NotReady;
use memory::Busy;
use model::Model;
pub use page::{Page, Section, section};
use pages::Edge;
pub use past::{Commit, Day, Days, Filed, Recent, Span, Spanned, Then, Worked};
pub use policy::FILE as POLICY_FILE;
pub use quote::NotSaid;
pub use relation::Relation;
use remote::Remote;
pub use remote::Unpushed;
pub use said::{Said, Whose};
pub use search::{Covered, Found, Partial, Results, Search};
pub use signs::{Sign, SignKind, Signs};
pub use sources::Unread;
pub use tend::{Left, Moved, Tended, Way};
pub use writes::{From, New, Version, Written, version};

/// A brain's folder, open for reading.
pub struct Brain {
    folder: Arc<Folder>,
    sources: PathBuf,
    index: Arc<Index>,
    /// Keeps the index as the files are, until dropped.
    follower: Follower,
    /// Answers questions by what they mean; none without a model.
    meaning: Option<Meaning>,
    /// Pushes what is committed, until dropped.
    remote: Remote,
    changed: past::Changed,
    signs: Mutex<signs::Cache>,
}

/// What a commit is for.
#[derive(Clone, Copy, Debug)]
pub struct Message<'a> {
    pub text: &'a str,
    /// It is not pushed for its own sake: it waits for another that is.
    pub is_local: bool,
    /// Everything is looked at and checked, and nothing is changed.
    pub is_trial: bool,
}

impl<'a> std::convert::From<&'a str> for Message<'a> {
    fn from(text: &'a str) -> Message<'a> {
        Message {
            text,
            is_local: false,
            is_trial: false,
        }
    }
}

/// Where a brain's files are.
pub struct Places {
    /// The folder of Markdown, which may be empty.
    pub pages: PathBuf,
    /// The files its sources were made from, each named by its hash.
    pub sources: PathBuf,
    /// What is worked out from the two. It may be deleted at any time.
    pub index: PathBuf,
    /// The files that searching by meaning needs (`scripts/brain-model`);
    /// none to search by word alone.
    pub model: Option<PathBuf>,
    /// The policy of a brain that has no policy file; empty for none.
    pub policy: String,
}

/// A page with what it names and what names it.
pub struct Shown {
    pub page: Arc<Page>,
    /// Its file, on this machine.
    pub file: PathBuf,
    /// The whole file.
    pub text: String,
    /// What stands for this text, to write the page from.
    pub version: String,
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

/// The slug a link is to, and the page that means.
pub struct Link {
    pub target: String,
    pub page: Option<Arc<Page>>,
    /// The ways the page's text writes it, such as `../rig/knots.md`. None
    /// for a relationship.
    pub written: Vec<String>,
}

/// What the brain sorts its pages by.
#[derive(Debug, Default)]
pub struct Sorts {
    /// The folders at the top that pages are in.
    pub collections: Vec<String>,
    /// The kinds its policy knows; none where it names none, nor types.
    pub kinds: Vec<String>,
    pub entities: Vec<String>,
}

/// The file a page was made from.
pub struct Source {
    pub page: Arc<Page>,
    /// Where it came from, as the page says.
    pub origin: String,
    /// None when it is named where it is, and not kept here.
    pub stored: Option<Stored>,
}

pub struct Stored {
    /// The hash in its name, which the page gives.
    pub sha256: String,
    /// What its name ends in, such as md.
    pub kind: String,
    pub text: Result<String, Unread>,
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

/// What became of files that were to be committed.
#[derive(Debug, Default)]
pub struct Committed {
    /// None when there was nothing to commit, or a problem refused it.
    pub commit: Option<String>,
    pub files: Vec<String>,
    pub checked: Checked,
}

/// How long a commit waits for other programs to let go of the repository,
/// and how long a start does.
const WAIT: Duration = Duration::from_secs(30);
const WAIT_AT_START: Duration = Duration::from_secs(2);
/// How long an app's question for what changed waits for the index, once the
/// files are looked at.
const WAIT_FOR_INDEX: Duration = Duration::from_secs(2);
/// How much is said of what commits made past the brain brought.
const TOLD: usize = 20;

/// Settles what a commit that was interrupted left in the repository of the
/// brain at `pages`, and says what that was; none when there was nothing. A
/// server does the same when it starts and before each commit.
pub fn repair(pages: &Path) -> Result<Option<String>, Error> {
    commits::settle(pages, Instant::now() + WAIT)
}

impl Brain {
    pub fn open(places: &Places) -> Result<Brain, Error> {
        let model = places.model.clone().map(|model| {
            let open = move || Ok(Box::new(Model::open(&model)?) as Box<dyn model::Embed>);
            Box::new(open) as Box<meaning::Open>
        });
        Brain::open_with(places, model)
    }

    fn open_with(places: &Places, model: Option<Box<meaning::Open>>) -> Result<Brain, Error> {
        match commits::settle(&places.pages, Instant::now() + WAIT_AT_START) {
            Ok(None) => {}
            Ok(Some(settled)) => eprintln!("ahjo: {settled}"),
            Err(error) => eprintln!("ahjo: {}", error.message),
        }
        let (index, mut writer, known) = Index::open(places);
        let folder = Arc::new(Folder::new(&places.pages, &places.policy, known));
        writer.begin(&folder.now()?);
        let meaning = model.map(|open| Meaning::start(&places.pages, &places.index, open));
        let tell = meaning.as_ref().map(Meaning::teller);
        let follower = Follower::start(folder.clone(), writer, move |now| {
            let _busy = Busy;
            if let Some(tell) = &tell {
                tell(now);
            }
        });
        Ok(Brain {
            folder,
            sources: places.sources.clone(),
            index,
            follower,
            meaning,
            remote: Remote::start(&places.pages),
            changed: past::Changed::default(),
            signs: Mutex::default(),
        })
    }

    /// Returns once a search finds the files as they stood when it was called.
    pub fn caught_up(&self) {
        self.follower.catch_up();
    }

    /// Commits what changed in the files at `paths`, deleted ones included,
    /// or in the whole brain, when the check finds no problem in it. What
    /// is committed is what was checked, also when a file changes meanwhile.
    /// Others' work in the files and in Git's index stays as it is.
    pub fn commit<'a>(
        &self,
        message: impl Into<Message<'a>>,
        paths: Option<&[String]>,
    ) -> Result<Committed, Error> {
        let message = message.into();
        let bad = |message: &str| Err(Error::new("bad_request", message));
        if message.text.trim().is_empty() {
            return bad("a commit needs a message");
        }
        if paths.is_some_and(<[String]>::is_empty) {
            return bad("name the files to commit, or say all");
        }
        let root = &self.folder.root;
        let mut turn = Turn::take(root, Instant::now() + WAIT)?;
        turn.is_local = message.is_local;
        let settled = turn.settled.take();
        let mut tries = 0;
        let (changed, checked) = loop {
            let changed = turn.changed(root, paths)?;
            turn.copy(&changed.files)?;
            commits::at("copied");
            let now = self.folder.now()?;
            if let Some(checked) = now.check_copies(root, &turn.copies(), &changed.files, false) {
                break (changed, checked);
            }
            tries += 1;
            if tries == 5 {
                let message = "files keep coming and going while they are checked; try again";
                return Err(Error::new("git_busy", message));
            }
        };
        commits::at("checked");
        if !checked.problems.is_empty() {
            return Ok(Committed {
                checked,
                ..Committed::default()
            });
        }
        let made = match changed.files.is_empty() {
            true => None,
            false => turn.commit(message.text, &changed.files)?,
        };
        Ok(self.finish(turn, made, settled, checked, changed.repositories))
    }

    /// Gives the turn back, and says what became of a commit.
    fn finish(
        &self,
        mut turn: Turn,
        made: Option<Made>,
        settled: Option<String>,
        mut checked: Checked,
        repositories: Vec<String>,
    ) -> Committed {
        // The commit stands whatever becomes of this.
        let outside = turn.outside(made.as_ref());
        drop(turn);
        // What is due is in the journal, also what settling found.
        self.remote.push();

        let mut told = |text: String, paths: Vec<String>| {
            checked.warnings.push(Finding { paths, text });
        };
        if let Some(settled) = settled {
            told(settled, Vec::new());
        }
        for path in repositories {
            let text = format!("{path} is a Git repository of its own, and was not committed");
            told(text, vec![path]);
        }
        let outside = outside.and_then(|files| match files.is_empty() {
            true => Ok(Vec::new()),
            false => Ok(self.check(Some(&files))?.problems),
        });
        match outside {
            Ok(mut found) => {
                let more = found.len().saturating_sub(TOLD);
                found.truncate(TOLD);
                for Finding { paths, text } in found {
                    told(format!("committed with Git, unchecked: {text}"), paths);
                }
                if more > 0 {
                    let text = format!("and {more} more like it, which brain check lists");
                    told(text, Vec::new());
                }
            }
            Err(error) => {
                let why = error.message;
                let text = format!("what was committed with Git could not be checked: {why}");
                told(text, Vec::new());
            }
        }
        let (commit, files) = match made {
            Some(made) => (Some(made.commit), made.files),
            None => (None, Vec::new()),
        };
        self.caught_up();
        Committed {
            commit,
            files,
            checked,
        }
    }

    /// Brings what the remote has and this clone lacks, as a merge, and then
    /// pushes. No commit falls inside it. How many commits came, and what is
    /// wrong in the pages they changed.
    pub fn pull(&self) -> Result<(usize, Checked), Error> {
        // Before the turn: commits need not wait for a push to end.
        let quiet = self.remote.quiet();
        let mut turn = Turn::take(&self.folder.root, Instant::now() + WAIT)?;
        let settled = turn.settled.take();
        let brought = turn.pull(|| self.remote.is_closed());
        if brought.is_err() {
            // The branch may be another by now, with a lock on it.
            self.remote.push();
        }
        let brought = brought?;
        drop(quiet);
        let done = self.finish(turn, None, settled, Checked::default(), Vec::new());
        self.remote.push_now();
        Ok((brought, done.checked))
    }

    /// The commits that could not be pushed; none when all are on the remote,
    /// on their way, or nobody's to push.
    pub fn unpushed(&self) -> Option<Unpushed> {
        self.remote.unpushed()
    }

    /// A lock of Git's that stands in the way of pulls and that nobody seems to
    /// hold any more, and what to do; none when there is none.
    pub fn stuck_lock(&self) -> Option<String> {
        self.remote.stuck_lock()
    }

    /// A maintenance lock of Git's that nobody holds any more and that keeps
    /// Git from packing the history, and what to do; none when there is none.
    pub fn stuck_maintenance(&self) -> Option<String> {
        self.remote.stuck_maintenance()
    }

    /// Its server stops: what waits for the remote ends, a pull too, and is
    /// not begun again. All else goes on until the brain is dropped.
    pub fn close(&self) {
        self.remote.close();
    }

    /// What differs from the last commit, as paths in the brain.
    pub fn uncommitted(&self) -> Result<Vec<String>, Error> {
        commits::uncommitted(&self.folder.root)
    }

    /// The pages that `asked` finds, the best first. It answers from the
    /// index, which follows the files within a moment.
    pub fn search(&self, asked: &Search) -> Result<Results, Error> {
        let view = self.index.view()?;
        if let Some(name) = &asked.collection {
            let known = collections(&view.moment);
            if !known.contains(name.as_str()) {
                let known = known.into_iter().collect::<Vec<_>>().join(", ");
                let message = format!("there is no collection {name}; this brain has {known}");
                return Err(Error::new("bad_request", message));
            }
        }
        if let Some(name) = (asked.about.iter()).find(|name| {
            name.is_empty() || !view.moment.pages.iter().any(|page| page.goes_by(name))
        }) {
            let message = format!(
                "no page goes by {name:?}: `brain search --about` lists the names there are"
            );
            return Err(Error::new("bad_request", message));
        }
        let _busy = Busy;
        let found = view.search(&self.folder.root, asked, self.meaning.as_ref());
        found.map_err(|failed| self.follower.told(&view.db, failed))
    }

    /// What changed in the pages after `mark`, for an app that keeps them:
    /// everything when the mark is of another index. An app that has just
    /// been told that a page is gone asks at once, and nothing makes it ask
    /// again for what came a moment too late. So the index follows the files
    /// first, and where that takes too long the answer is partial.
    pub fn since(&self, mark: &Mark) -> Result<Changes, Error> {
        let mut view = self.index.view()?;
        let mut is_late = false;
        if view.partial.is_none()
            && !(view.is_followed && Arc::ptr_eq(&view.moment, &self.folder.now()?))
        {
            let is_in_time = self.follower.catch_up_within(WAIT_FOR_INDEX);
            view = self.index.view()?;
            is_late = !(is_in_time && view.is_followed);
        }
        let mut changes =
            (view.since(mark)).map_err(|failed| self.follower.told(&view.db, failed))?;
        if is_late && changes.partial.is_none() {
            let of = view.moment.pages.count();
            changes.partial = Some(Partial {
                done: of,
                of,
                was_damaged: false,
            });
        }
        Ok(changes)
    }

    /// Why questions are answered by word alone, when something is wrong.
    pub fn meaning_fault(&self) -> Option<String> {
        self.meaning.as_ref().and_then(Meaning::fault)
    }

    /// What its pages are sorted by now.
    pub fn sorts(&self) -> Result<Sorts, Error> {
        let now = self.folder.now()?;
        Ok(Sorts {
            collections: collections(&now).into_iter().map(str::to_owned).collect(),
            kinds: (now.policy.kinds.iter())
                .flat_map(|kinds| kinds.keys().cloned())
                .collect(),
            entities: now.policy.entities.clone().unwrap_or_default(),
        })
    }

    /// The file that the page `name` was made from, with its text.
    pub fn source(&self, name: &str) -> Result<Source, Error> {
        let (_, page, text) = self.text(name)?;
        let mut fields = front::Fields::read(&front::split(&text));
        let origin = fields.one("origin_path");
        if page.stored.is_none() && origin.is_empty() {
            let message = format!("{} was made from no source that it names", page.path);
            return Err(Error::new("no_source", message));
        }
        let stored = page.stored.as_ref().map(|name| Stored {
            sha256: name.split('.').next().unwrap_or_default().to_owned(),
            kind: (name.rsplit_once('.')).map_or_else(String::new, |(_, kind)| kind.to_lowercase()),
            text: sources::read(&self.sources, name),
        });
        Ok(Source {
            page,
            origin,
            stored,
        })
    }

    /// The page `name` means, with its text, and the brain as it was when
    /// the page read so.
    fn text(&self, name: &str) -> Result<(Arc<Moment>, Arc<Page>, String), Error> {
        let unreadable = |page: &Page, why: &str| {
            let file = self.folder.root.join(&page.path);
            Error::new("unreadable_page", format!("{} {why}", file.display()))
        };
        let mut tries = 0;
        loop {
            let now = self.folder.now()?;
            let meant = now.pages.meant(name);
            let page = (*meant.first().ok_or_else(|| no_page(name))?).clone();
            if let Some(fault) = &page.fault {
                return Err(unreadable(&page, fault));
            }
            let text = pages::read(&self.folder.root.join(&page.path))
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
        let file = self.folder.root.join(&page.path);

        let link = |target: &String| Link {
            target: target.clone(),
            page: pages.linked(target).cloned(),
            written: Vec::new(),
        };
        let held = pages.edges_from(&page.slug);
        let held = (held.iter()).map(|edge| (edge.relation.name(), link(&edge.target)));
        let mut naming = pages.edges_to(&page.slug);
        naming.retain(|edge| edge.from.slug != page.slug);
        let from = |page: &Arc<Page>| Link {
            target: page.slug.clone(),
            page: Some(page.clone()),
            written: Vec::new(),
        };
        let mut links: Vec<Link> = page.links.iter().map(link).collect();
        let home = page.expired_from.as_deref().unwrap_or(&page.path);
        for (slug, target) in links::targets(front::split(&text).body, home) {
            if let Some(link) = links.iter_mut().find(|link| link.target == slug)
                && !link.written.contains(&target)
            {
                link.written.push(target);
            }
        }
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
            linked_from: (pages.linking_to(&page.slug).into_iter())
                .filter(|other| !linked.contains(other.slug.as_str()) && other.path != page.path)
                .cloned()
                .collect(),
            links,
            page,
            file,
            version: writes::version(text.as_bytes()),
            text,
        })
    }

    /// The pages in `folder`, however deep, by path: all of them for an
    /// empty one.
    pub fn inside(&self, folder: &str) -> Result<Vec<Arc<Page>>, Error> {
        let now = self.folder.now()?;
        Ok(match folder {
            "" => now.pages.iter().cloned().collect(),
            folder => now.pages.inside(folder).cloned().collect(),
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
        let now = self.folder.now()?;
        let meant = now.pages.meant(name);
        let slug = meant.first().ok_or_else(|| no_page(name))?.slug.clone();
        // The relationships of the page `at`, each with its other end.
        let around = |at: &str| {
            let mut found: Vec<(Edge, String)> = Vec::new();
            if direction != Direction::In {
                let held = now.pages.edges_from(at).into_iter();
                found.extend(held.filter_map(|edge| {
                    let to = edge.to.clone().filter(|to| to != at)?;
                    Some((edge, to))
                }));
            }
            if direction != Direction::Out {
                let naming = now.pages.edges_to(at).into_iter();
                found.extend((naming.filter(|edge| edge.from.slug != at)).map(|edge| {
                    let from = edge.from.slug.clone();
                    (edge, from)
                }));
            }
            found.sort_by(|(a, _), (b, _)| (&a.from.path, a.at).cmp(&(&b.from.path, b.at)));
            found
        };
        let (mut steps, mut taken) = (Vec::new(), HashSet::new());
        let mut visited: HashSet<String> = HashSet::from([slug.clone()]);
        let mut frontier = vec![slug.clone()];
        for depth in 1..=hops {
            let mut next = Vec::new();
            for (edge, other) in frontier.iter().flat_map(|at| around(at)) {
                let to = edge.to.clone().unwrap_or_default();
                if !taken.insert((edge.from.path.clone(), edge.relation, to.clone())) {
                    continue;
                }
                steps.push(Step {
                    from: edge.from.slug.clone(),
                    path: edge.from.path.clone(),
                    relation: edge.relation,
                    to,
                    depth,
                });
                if visited.insert(other.clone()) {
                    next.push(other);
                }
            }
            frontier = next;
        }
        Ok((slug, steps))
    }

    /// Pages that declare an Entity, of type `kind` if one is named.
    pub fn entities(&self, kind: Option<&str>) -> Result<Vec<Arc<Page>>, Error> {
        let now = self.folder.now()?;
        Ok(of_type(&now, kind)?.cloned().collect())
    }

    /// The Entities called `name`: more than one when the name is shared.
    pub fn entity(&self, name: &str, kind: Option<&str>) -> Result<Vec<Entity>, Error> {
        let now = self.folder.now()?;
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
                    file: self.folder.root.join(&page.path),
                    linked_from: linked_from.into_values().cloned().collect(),
                    names: (names.into_iter())
                        .filter(|name| *name != page.slug)
                        .collect(),
                    page: (*page).clone(),
                }
            })
            .collect())
    }

    /// The names a search can be narrowed by, each once with how many pages
    /// go by it, the most first: the facets, then the folders of each
    /// collection, then the origins that are neither. A search takes a day or
    /// a sentence too, which are not listed.
    pub fn names(&self) -> Result<Vec<Names>, Error> {
        let _busy = Busy;
        let now = self.folder.now()?;
        let held = || now.pages.iter().filter(|page| !page.is_archived);
        let keeps_records = |name: &str| {
            (now.policy.collections.as_ref())
                .and_then(|all| all.get(name))
                .is_some_and(|collection| collection.records)
        };
        // A folder counts to the collection that has it nearest to its top, and
        // to one that only keeps records where no other has it as near.
        let mut folders: BTreeMap<String, (usize, bool, &str)> = BTreeMap::new();
        let mut facets = BTreeSet::new();
        let mut origins = BTreeSet::new();
        let mut counts: HashMap<String, usize> = HashMap::new();
        for page in held() {
            let mut own = BTreeSet::new();
            for (depth, name) in page.folders().enumerate() {
                let of = page.collection.as_str();
                let place = (depth, keeps_records(of), of);
                let name = name.to_lowercase();
                (folders.entry(name.clone()))
                    .and_modify(|first| *first = place.min(*first))
                    .or_insert(place);
                own.insert(name);
            }
            for facet in &page.facets {
                facets.insert(facet.to_lowercase());
                own.insert(facet.to_lowercase());
            }
            if !page.origin.is_empty() {
                origins.insert(page.origin.to_lowercase());
                own.insert(page.origin.to_lowercase());
            }
            for name in own {
                *counts.entry(name).or_default() += 1;
            }
        }
        // A day and a sentence say where a page came from and name no subject.
        let is_name = |name: &String| {
            name.starts_with(|first: char| first.is_alphabetic()) && !name.contains(' ')
                || facets.contains(name)
        };
        folders.retain(|name, _| is_name(name));
        origins
            .retain(|name| is_name(name) && !facets.contains(name) && !folders.contains_key(name));
        let mut groups = vec![("facets".to_owned(), facets.iter().cloned().collect())];
        for collection in collections(&now) {
            let of_it = (folders.iter())
                .filter(|(name, (.., of))| *of == collection && !facets.contains(*name))
                .map(|(name, _)| name.clone())
                .collect();
            groups.push((collection.to_owned(), of_it));
        }
        groups.push((
            "origins".to_owned(),
            origins.into_iter().collect::<Vec<_>>(),
        ));
        Ok((groups.into_iter())
            .filter(|(_, names)| !names.is_empty())
            .map(|(group, names)| {
                let mut names: Vec<(String, usize)> = (names.into_iter())
                    .map(|name| (name.clone(), counts.get(&name).copied().unwrap_or_default()))
                    .collect();
                names.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                (group, names)
            })
            .collect())
    }

    /// The pages that are on the map, by path, of one `facet` if one is
    /// named; and the facets the brain lists, or its pages have where it lists
    /// none.
    pub fn topics(&self, facet: Option<&str>) -> Result<(Vec<String>, Vec<Arc<Page>>), Error> {
        let _busy = Busy;
        let now = self.folder.now()?;
        let mut facets = now.check(&self.folder.root).facets();
        if facets.is_empty() {
            let all: BTreeSet<&String> = mapped(&now).flat_map(|page| &page.facets).collect();
            facets = all.into_iter().cloned().collect();
        }
        let pages = mapped(&now)
            .filter(|page| facet.is_none_or(|facet| page.facets.iter().any(|of| of == facet)))
            .cloned()
            .collect();
        Ok((facets, pages))
    }

    /// The brain's pages by facet, with their summaries, as Markdown; those
    /// of one `facet` if one is named.
    pub fn map(&self, facet: Option<&str>) -> Result<String, Error> {
        let _busy = Busy;
        let now = self.folder.now()?;
        let mut groups: BTreeMap<&str, Vec<&Page>> = BTreeMap::new();
        for page in mapped(&now) {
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
        let listed = now.check(&self.folder.root).facets();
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
        let _busy = Busy;
        Ok(self.folder.now()?.check(&self.folder.root).run(paths))
    }
}

/// The folders at the top that pages are in, or that the policy names.
fn collections(now: &Moment) -> BTreeSet<&str> {
    let mut known: BTreeSet<&str> = match &now.policy.collections {
        Some(known) => known.keys().map(String::as_str).collect(),
        None => (now.pages.iter())
            .map(|page| page.collection.as_str())
            .collect(),
    };
    known.remove("");
    known
}

/// What a group of names is of, and each name with how many pages go by it.
pub type Names = (String, Vec<(String, usize)>);

/// The pages that are on the map.
fn mapped(now: &Moment) -> impl Iterator<Item = &Arc<Page>> {
    let day = expiry::today();
    (now.pages.iter()).filter(move |page| {
        !page.is_archived
            && page.fault.is_none()
            && page.expires.as_ref().is_none_or(|until| *until >= day)
            && (now.policy.map.as_ref()).is_none_or(|kind| *kind == page.kind)
    })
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
    let all = now.pages.entities().into_iter();
    Ok(all.filter(move |page| kind.is_none_or(|kind| page.entity == kind)))
}
