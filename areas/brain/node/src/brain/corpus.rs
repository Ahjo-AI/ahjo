//! The corpus checkout, read by the brain's own engine ([`ahjo_brain_engine`]).
//!
//! Every page is named by its corpus-relative path with `/` separators. A path
//! that is absolute, climbs out, passes through a dot-folder, or resolves
//! through a symlink to somewhere outside the corpus is refused. What is
//! worked out from the pages is kept in the node's own folder, so the corpus
//! is only read.

use ahjo_brain_contract::pages::{DayWorked, DaysListed, FiledListed, FiledPage, SyncedPage};
use ahjo_brain_contract::pages::{PageLine, PageMark, PagesSynced, PartialIndex};
use ahjo_brain_contract::{Collection, File, Link, Page, PageRef, Text};
use ahjo_brain_engine::{self as engine, Brain, Mark, Places, Shown};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result, bail};
use axum::http::StatusCode;

use super::refusal::Refusal;

/// The most bytes read from one page: the Brain shows prose, not archives.
pub const PAGE_LIMIT: u64 = 1 << 20;

/// The most pages one read of texts takes: an app asks in batches.
pub const TEXTS_LIMIT: usize = 500;

/// What a brain from before Ahjo Brain goes by, as it has no policy file.
const POLICY: &str = r#"
inbox = "knowledge/_inbox"

[kinds.source]
record = true

[kinds.user-note]
record = true
"#;

pub struct Corpus {
    root: PathBuf,
    /// Where what is worked out from the pages is kept.
    index: PathBuf,
    /// Opened when it is first asked, as many nodes are never asked.
    brain: Mutex<Option<Arc<Brain>>>,
}

impl Corpus {
    /// The corpus at `root`, which must be a directory.
    pub fn open(root: &Path, index: &Path) -> Result<Corpus> {
        let root = root
            .canonicalize()
            .with_context(|| format!("brain corpus {}", root.display()))?;
        if !root.is_dir() {
            bail!("brain corpus {} is not a directory", root.display());
        }
        Ok(Corpus {
            root,
            index: index.to_owned(),
            brain: Mutex::default(),
        })
    }

    fn brain(&self) -> Result<Arc<Brain>, Refusal> {
        let mut opened = self.brain.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(brain) = &*opened {
            return Ok(brain.clone());
        }
        let brain = Brain::open(&Places {
            pages: self.root.clone(),
            sources: self.root.join("sources"),
            index: self.index.clone(),
            model: None,
            policy: POLICY.to_owned(),
        })?;
        Ok(opened.insert(Arc::new(brain)).clone())
    }

    /// Reads the page at `path`, with its links and backlinks.
    pub fn page(&self, path: &str) -> Result<Page, Refusal> {
        self.existing(path)?;
        let brain = self.brain()?;
        let shown = brain.show(path)?;
        if shown.page.path != path {
            return Err(Refusal::new(StatusCode::NOT_FOUND, "No such page"));
        }
        let links: Vec<Link> = (shown.links.iter())
            .flat_map(|link| {
                // A page may be linked by its title here.
                let titled = |written: &str| brain.show(written).ok().map(|shown| shown.page);
                (link.written.iter()).map(move |written| Link {
                    page: (link.page.clone().or_else(|| titled(written))).map(|to| reference(&to)),
                    target: written.clone(),
                })
            })
            .collect();
        let backlinks = backlinks(&shown);
        let mut related: Vec<PageRef> = (links.iter())
            .filter_map(|link| link.page.clone())
            .chain(backlinks.iter().cloned())
            .filter(|page| page.path != path)
            .collect();
        by_title(&mut related);
        let front: usize = (shown.text.split_inclusive('\n'))
            .take(shown.page.front_lines)
            .map(str::len)
            .sum();
        let (front, body) = shown.text.split_at(front);
        let about = reference(&shown.page);
        Ok(Page {
            path: about.path,
            file: shown.file.display().to_string(),
            title: about.title,
            kind: about.kind,
            summary: shown.page.summary.clone(),
            front: front.to_owned(),
            body: body.to_owned(),
            links,
            related,
            backlinks,
            updated: String::new(),
            author: String::new(),
            history: Vec::new(),
            history_error: None,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The corpus's top-level folders with their page counts, by name.
    pub fn collections(&self) -> Result<Vec<Collection>, Refusal> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for item in fs::read_dir(&self.root).into_iter().flatten().flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            if !name.starts_with('.') && item.file_type().is_ok_and(|kind| kind.is_dir()) {
                counts.insert(name, 0);
            }
        }
        for page in self.brain()?.inside("")? {
            if let Some(count) = counts.get_mut(&page.collection) {
                *count += 1;
            }
        }
        Ok((counts.into_iter())
            .map(|(name, pages)| Collection { name, pages })
            .collect())
    }

    /// The pages of one collection, by path.
    pub fn collection(&self, name: &str) -> Result<Vec<PageRef>, Refusal> {
        if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\']) {
            return Err(Refusal::new(StatusCode::FORBIDDEN, "No such collection"));
        }
        if !self.root.join(name).is_dir() {
            return Err(Refusal::new(StatusCode::NOT_FOUND, "No such collection"));
        }
        let pages = self.brain()?.inside(name)?;
        Ok(pages.iter().map(|page| reference(page)).collect())
    }

    /// Every page there is, by its path.
    pub fn references(&self) -> Result<BTreeMap<String, PageRef>, Refusal> {
        let pages = self.brain()?.inside("")?;
        Ok((pages.iter())
            .map(|page| (page.path.clone(), reference(page)))
            .collect())
    }

    /// What changed since `after`, for an app that keeps the pages.
    pub fn synced(&self, after: PageMark) -> Result<PagesSynced, Refusal> {
        let changes = self.brain()?.since(&Mark {
            index: after.index,
            change: after.change,
        })?;
        let is_before = self.is_before();
        let pages = (changes.pages.into_iter())
            .filter(|changed| !is_before || is_listed(&changed.page.path))
            .map(|changed| SyncedPage {
                is_record: changed.is_record
                    || (is_before && changed.page.path.starts_with("evidence/")),
                page: line(&changed.page),
                aliases: changed.page.aliases.clone(),
                origin: changed.page.origin.clone(),
                updated: changed.page.updated.clone(),
                modified: changed.modified,
                words: changed.page.words,
                is_inbox: changed.is_inbox,
                links: changed.links,
            });
        Ok(PagesSynced {
            is_whole: changes.is_whole,
            pages: pages.collect(),
            gone: changes.gone,
            inbox: changes.inbox,
            mark: PageMark {
                index: changes.mark.index,
                change: changes.mark.change,
            },
            has_more: changes.has_more,
            partial: changes.partial.map(|partial| PartialIndex {
                done: partial.done,
                of: partial.of,
                was_damaged: partial.was_damaged,
            }),
        })
    }

    /// Which pages were worked on, day by day.
    pub fn worked(&self) -> Result<DaysListed, Refusal> {
        let worked = self.brain()?.worked()?;
        Ok(DaysListed {
            days: (worked.days.into_iter())
                .map(|day| DayWorked {
                    day: day.day,
                    pages: day.pages,
                    gone: day.gone,
                })
                .collect(),
            reordered: worked.reordered,
            ..DaysListed::default()
        })
    }

    /// What became of the pages that were in the inbox.
    pub fn filed(&self) -> Result<FiledListed, Refusal> {
        let filed = self.brain()?.filed()?;
        Ok(FiledListed {
            filed: (filed.into_iter())
                .map(|filed| FiledPage {
                    path: filed.path,
                    title: filed.title,
                    origin: filed.origin,
                    time: filed.time,
                    to: filed.to,
                    is_moved: filed.is_moved,
                })
                .collect(),
        })
    }

    /// Whether the brain is from before Ahjo Brain, and so has no policy file.
    fn is_before(&self) -> bool {
        !self.root.join("brain.toml").exists()
    }

    /// The file a page names, which must be there.
    pub fn existing(&self, path: &str) -> Result<PathBuf, Refusal> {
        let file = self.resolve(path)?;
        match file.is_file() {
            true => Ok(file),
            false => Err(Refusal::new(StatusCode::NOT_FOUND, "No such page")),
        }
    }

    /// Whether there is anything at the page path `path`, a path that
    /// would be inside the corpus.
    pub fn exists(&self, path: &str) -> Result<bool, Refusal> {
        let relative = self.page_path(path)?;
        let file = self.root.join(relative);
        if file.symlink_metadata().is_ok() {
            return self.resolve(path).map(|_| true);
        }
        // Not there yet: the nearest folder that is must be inside.
        let inside = file
            .ancestors()
            .find_map(|folder| folder.canonicalize().ok())
            .is_some_and(|real| real.starts_with(&self.root));
        match inside {
            true => Ok(false),
            false => Err(outside()),
        }
    }

    /// The file a corpus-relative page path names, inside the corpus.
    fn resolve(&self, path: &str) -> Result<PathBuf, Refusal> {
        let relative = self.page_path(path)?;
        let file = self.root.join(relative);
        match file.canonicalize() {
            Ok(real) if real.starts_with(&self.root) => Ok(real),
            Ok(_) => Err(outside()),
            Err(_) => Err(Refusal::new(StatusCode::NOT_FOUND, "No such page")),
        }
    }

    /// `path` as a plain relative path to a `.md` file.
    fn page_path<'a>(&self, path: &'a str) -> Result<&'a Path, Refusal> {
        let relative = Path::new(path);
        let plain = relative.components().all(|c| match c {
            Component::Normal(part) => !part.to_string_lossy().starts_with('.'),
            _ => false,
        });
        if path.is_empty() || path.contains('\\') || !plain {
            return Err(outside());
        }
        if !path.ends_with(".md") {
            return Err(Refusal::new(
                StatusCode::BAD_REQUEST,
                "A page is a .md file",
            ));
        }
        Ok(relative)
    }

    /// Every page file, with its size and when it last changed.
    pub fn listing(&self) -> Result<Vec<File>, Refusal> {
        let pages = self.brain()?.inside("")?;
        Ok((pages.iter())
            .filter_map(|page| {
                let meta = fs::metadata(self.root.join(&page.path)).ok()?;
                let modified = meta
                    .modified()
                    .ok()?
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?
                    .as_nanos() as u64;
                Some(File {
                    path: page.path.clone(),
                    size: meta.len(),
                    modified,
                })
            })
            .collect())
    }

    /// The whole texts of the pages at `paths`; one not there is left out.
    pub fn texts(&self, paths: &[String]) -> Result<Vec<Text>, Refusal> {
        if paths.len() > TEXTS_LIMIT {
            return Err(Refusal::new(
                StatusCode::BAD_REQUEST,
                format!("At most {TEXTS_LIMIT} pages at a time"),
            ));
        }
        let mut texts = Vec::with_capacity(paths.len());
        for path in paths {
            let file = match self.existing(path) {
                Ok(file) => file,
                Err(r) if r.status == StatusCode::NOT_FOUND => continue,
                Err(r) => return Err(r),
            };
            if let Ok(text) = read_page(&file) {
                texts.push(Text {
                    path: path.clone(),
                    text,
                });
            }
        }
        Ok(texts)
    }
}

/// Whether a brain from before Ahjo Brain lists the page at `path`: one of
/// its four collections, but for the maps made of it and what a project's
/// folder holds beside its one page.
fn is_listed(path: &str) -> bool {
    match path.split('/').collect::<Vec<_>>().as_slice() {
        ["projects", folder, name] => *name == format!("project-{folder}.md"),
        ["knowledge", "maps", ..] | ["knowledge", _] | ["projects", ..] => false,
        [top, _, ..] => ["knowledge", "evidence", "self"].contains(top),
        _ => false,
    }
}

/// The pages that link to the one `shown`, those it links to included.
fn backlinks(shown: &Shown) -> Vec<PageRef> {
    let linked = (shown.links.iter()).filter_map(|link| link.page.as_ref());
    let mut found: Vec<PageRef> = linked
        .filter(|page| page.path != shown.page.path && page.links_to(&shown.page))
        .chain(&shown.linked_from)
        .map(|page| reference(page))
        .collect();
    by_title(&mut found);
    found
}

fn by_title(pages: &mut Vec<PageRef>) {
    pages.sort_by_key(|page| (page.title.to_lowercase(), page.path.clone()));
    pages.dedup_by(|a, b| a.path == b.path);
}

/// A page by its title and kind.
fn reference(page: &engine::Page) -> PageRef {
    PageRef {
        path: page.path.clone(),
        title: page.title.clone(),
        kind: match page.kind.as_str() {
            "" if page.collection == "self" => "self".into(),
            kind => kind.into(),
        },
    }
}

fn line(page: &engine::Page) -> PageLine {
    PageLine {
        slug: page.slug.clone(),
        path: page.path.clone(),
        collection: page.collection.clone(),
        kind: reference(page).kind,
        title: page.title.clone(),
        summary: page.summary.clone(),
        entity: page.entity.clone(),
        expires: page.expires.clone(),
        is_expired: page.is_archived,
        expired_on: page.expired_on.clone(),
    }
}

fn read_page(file: &Path) -> std::io::Result<String> {
    let mut bytes = Vec::new();
    fs::File::open(file)?
        .take(PAGE_LIMIT)
        .read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn outside() -> Refusal {
    Refusal::new(StatusCode::FORBIDDEN, "That path is outside the corpus")
}
