//! The brain's pages as the app draws them: each with its name, kind,
//! summary and day, the links between them, and the subjects they fall in.
//! The brain's home reads the pages; here they are only put in order.

use std::collections::{HashMap, HashSet};

use ahjo_brain_contract::pages::SyncedPage;

/// Which collection a filed record's subject is drawn with when several
/// collections have a subject of that name.
const HOME_ORDER: [&str; 3] = ["knowledge", "projects", "self"];

#[derive(Clone, Debug)]
pub struct Page {
    pub path: String,
    pub slug: String,
    pub title: String,
    pub kind: String,
    pub summary: String,
    pub updated: Option<i32>,
    /// When its file last changed, in nanoseconds since 1970.
    pub modified: u64,
    pub words: u32,
    pub aliases: Vec<String>,
    pub subject: usize,
    /// Who wrote it, where its header says.
    pub origin: String,
    /// A record kept as evidence rather than understanding, as the brain's
    /// own rules tell them apart.
    pub is_record: bool,
    /// It waits in the inbox for a place.
    pub is_waiting: bool,
}

#[derive(Clone, Debug)]
pub struct Subject {
    /// `collection/name`, or a collection for pages at its top.
    pub id: String,
    /// Said as a reader says it: `Game systems`.
    pub name: String,
    pub pages: Vec<usize>,
}

/// Every page, the links between them resolved, and the subjects they fall in.
#[derive(Clone, Debug, Default)]
pub struct Corpus {
    pub pages: Vec<Page>,
    pub subjects: Vec<Subject>,
    /// `(from, to)`, each pair once, no page to itself.
    pub links: Vec<(usize, usize)>,
    pub out: Vec<Vec<usize>>,
    pub inc: Vec<Vec<usize>>,
    by_slug: HashMap<String, usize>,
    by_path: HashMap<String, usize>,
}

impl Corpus {
    /// What `read` draws as; its pages are in the order of their paths.
    pub fn new(read: &[SyncedPage]) -> Corpus {
        let mut read: Vec<&SyncedPage> = read.iter().collect();
        read.sort_by(|a, b| a.page.path.cmp(&b.page.path));
        let subject_ids = subjects_of(read.iter().map(|it| it.page.path.as_str()));
        let mut subjects: Vec<Subject> = vec![];
        let mut subject_at: HashMap<&str, usize> = HashMap::new();
        let mut sorted_ids = subject_ids.clone();
        sorted_ids.sort();
        sorted_ids.dedup();
        for id in sorted_ids {
            subject_at.insert(id, subjects.len());
            subjects.push(Subject {
                name: subject_name(id),
                id: id.to_owned(),
                pages: vec![],
            });
        }
        let mut pages = Vec::with_capacity(read.len());
        let mut by_slug = HashMap::with_capacity(read.len());
        let mut by_path = HashMap::with_capacity(read.len());
        for (i, (it, id)) in read.iter().zip(&subject_ids).enumerate() {
            let subject = subject_at[id];
            subjects[subject].pages.push(i);
            by_slug.entry(it.page.slug.clone()).or_insert(i);
            by_path.insert(it.page.path.clone(), i);
            pages.push(Page {
                path: it.page.path.clone(),
                slug: it.page.slug.clone(),
                title: it.page.title.clone(),
                kind: it.page.kind.clone(),
                summary: it.page.summary.clone(),
                updated: it.updated.as_deref().and_then(julian),
                modified: it.modified,
                words: it.words,
                aliases: it.aliases.clone(),
                subject,
                origin: it.origin.clone(),
                is_record: it.is_record,
                is_waiting: it.is_inbox,
            });
        }
        let mut corpus = Corpus {
            out: vec![vec![]; pages.len()],
            inc: vec![vec![]; pages.len()],
            pages,
            subjects,
            links: vec![],
            by_slug,
            by_path,
        };
        corpus.links = corpus.links_of(&read);
        for &(from, to) in &corpus.links {
            corpus.out[from].push(to);
            corpus.inc[to].push(from);
        }
        corpus
    }

    /// The links of `read`, in its order. Finding where they lead is much of
    /// opening a large brain, so several threads share it.
    fn links_of(&self, read: &[&SyncedPage]) -> Vec<(usize, usize)> {
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
        let size = read.len().div_ceil(threads).max(1000);
        let of = |(part, pages): (usize, &[&SyncedPage])| -> Vec<(usize, usize)> {
            let numbered = (part * size..).zip(pages);
            numbered
                .flat_map(|(from, it)| it.links.iter().map(move |to| (from, to)))
                .filter_map(|(from, to)| Some((from, self.by_path(to)?)))
                .filter(|(from, to)| from != to)
                .collect()
        };
        std::thread::scope(|scope| {
            let parts: Vec<_> = (read.chunks(size).enumerate())
                .map(|part| scope.spawn(move || of(part)))
                .collect();
            (parts.into_iter())
                .flat_map(|part| part.join().expect("no lookup panics"))
                .collect()
        })
    }

    /// The page that a link being written will lead to: a slug, a path, or a
    /// title or alias. Where the links of a page as it is lead, its home says.
    pub fn resolve(&self, written: &str) -> Option<usize> {
        let written = written.trim();
        let target = written.split('#').next().unwrap_or(written).trim();
        if target.is_empty() {
            return None;
        }
        let slug = slug_of_ref(target);
        if let Some(&i) = self.by_slug.get(&slug) {
            return Some(i);
        }
        if let Some(&i) = self.by_path.get(target) {
            return Some(i);
        }
        let lower = slug.to_lowercase();
        self.pages.iter().position(|p| {
            p.title.to_lowercase() == lower || p.aliases.iter().any(|a| a.to_lowercase() == lower)
        })
    }

    pub fn by_path(&self, path: &str) -> Option<usize> {
        self.by_path.get(path).copied()
    }

    /// The pages whose title, aliases or name hold every word asked, best
    /// first: a title that starts with the words, then one that holds them,
    /// then an alias, then the file's name; understanding before evidence,
    /// shorter titles before longer. The search for when the brain is away.
    pub fn local_search(&self, query: &str, most: usize) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        if words.is_empty() {
            return vec![];
        }
        let holds = |text: &str| {
            let text = text.to_lowercase();
            words.iter().all(|w| text.contains(w))
        };
        let mut found: Vec<(u8, bool, usize, usize)> = self
            .pages
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let rank = if p.title.to_lowercase().starts_with(&query) {
                    0
                } else if holds(&p.title) {
                    1
                } else if p.aliases.iter().any(|a| holds(a)) {
                    2
                } else if holds(&p.slug.replace('-', " ")) {
                    3
                } else {
                    return None;
                };
                Some((rank, p.is_record, p.title.len(), i))
            })
            .collect();
        found.sort();
        found.into_iter().take(most).map(|f| f.3).collect()
    }

    /// The pages one link away either way, out first, each once.
    pub fn neighbours(&self, page: usize) -> Vec<usize> {
        let mut seen = HashSet::new();
        let both = self.out[page].iter().chain(&self.inc[page]).copied();
        both.filter(|&it| seen.insert(it)).collect()
    }
}

/// The subject each path is drawn in, in the order given.
///
/// A page sits in `collection/folder`. Records are kept by who produced them
/// (`evidence/sources/<subject>/…`, `evidence/desk/<project>/…`), so the
/// folder under the producer names the subject the record supports; where
/// another collection has a subject of that name the record is drawn with
/// it, and otherwise it stays with its producer.
pub fn subjects_of<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let paths: Vec<&str> = paths.collect();
    // `collection/folder`, or the collection alone for a page at its top.
    fn own(path: &str) -> &str {
        let mut ends = path.match_indices('/').map(|(at, _)| at);
        match (ends.next(), ends.next()) {
            (_, Some(end)) | (Some(end), None) => &path[..end],
            (None, None) => path,
        }
    }
    let rank = |collection: &str| {
        HOME_ORDER
            .iter()
            .position(|c| *c == collection)
            .unwrap_or(HOME_ORDER.len())
    };
    let mut homes: HashMap<&str, &str> = HashMap::new();
    for path in &paths {
        let id = own(path);
        let Some((collection, name)) = id.split_once('/') else {
            continue;
        };
        let better = match homes.get(name) {
            Some(held) => rank(collection) < rank(held.split('/').next().unwrap_or("")),
            None => true,
        };
        if better {
            homes.insert(name, id);
        }
    }
    paths
        .iter()
        .map(|path| {
            let mut parts = path.splitn(4, '/');
            if let (Some(collection), Some(_), Some(name), Some(_)) =
                (parts.next(), parts.next(), parts.next(), parts.next())
                && let Some(home) = homes.get(name)
                && home.split('/').next() != Some(collection)
            {
                return *home;
            }
            own(path)
        })
        .collect()
}

/// `knowledge/game-systems` as `Game systems`.
pub fn subject_name(id: &str) -> String {
    let last = id.rsplit('/').next().unwrap_or(id).replace(['-', '_'], " ");
    let mut chars = last.trim().chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => id.to_string(),
    }
}

/// `2026-10-22` as a Julian day.
pub fn julian(date: &str) -> Option<i32> {
    let mut parts = date.trim().get(..10)?.split('-');
    let y: i32 = parts.next()?.parse().ok()?;
    let m: u8 = parts.next()?.parse().ok()?;
    let d: u8 = parts.next()?.parse().ok()?;
    let month = time::Month::try_from(m).ok()?;
    time::Date::from_calendar_date(y, month, d)
        .ok()
        .map(|d| d.to_julian_day())
}

/// A page's slug: its file name, or its folder's for a `README.md`.
pub fn slug_of_path(path: &str) -> String {
    let mut parts = path.rsplit('/');
    let file = parts.next().unwrap_or(path);
    let stem = file.strip_suffix(".md").unwrap_or(file);
    if stem == "README" {
        parts.next().unwrap_or(stem).to_string()
    } else {
        stem.to_string()
    }
}

fn slug_of_ref(written: &str) -> String {
    let last = written.trim().rsplit('/').next().unwrap_or(written);
    last.strip_suffix(".md").unwrap_or(last).to_string()
}

/// Made-up pages for the tests of what draws them.
#[cfg(test)]
pub mod made {
    use super::*;
    use ahjo_brain_contract::pages::PageLine;

    /// A page at `path` called `title` that links to the pages at `links`.
    pub fn page(path: &str, title: &str, links: &[&str]) -> SyncedPage {
        SyncedPage {
            page: PageLine {
                slug: slug_of_path(path),
                path: path.into(),
                kind: "note".into(),
                title: title.into(),
                ..PageLine::default()
            },
            is_record: path.starts_with("evidence/"),
            links: links.iter().map(|it| it.to_string()).collect(),
            ..SyncedPage::default()
        }
    }

    pub fn of_kind(kind: &str, mut page: SyncedPage) -> SyncedPage {
        page.page.kind = kind.into();
        page
    }
}

#[cfg(test)]
mod tests {
    use super::made::page;
    use super::*;

    #[test]
    fn links_start_from_their_own_page_in_a_brain_that_threads_share() {
        let path = |i: usize| format!("knowledge/sea/p{i:04}.md");
        let pages: Vec<SyncedPage> = (0..2500)
            .map(|i| page(&path(i), "Page", &[&path(i + 1)]))
            .collect();
        let corpus = Corpus::new(&pages);
        let each: Vec<_> = (0..2499).map(|i| (i, i + 1)).collect();
        assert_eq!(corpus.links, each);
    }

    #[test]
    fn local_search_ranks_titles_then_aliases_then_names() {
        let mut moon = page("knowledge/sea/moon.md", "Moon", &[]);
        moon.aliases = vec!["tide maker".into()];
        let corpus = Corpus::new(&[
            page("evidence/sources/sea/tide-log.md", "Tide log", &[]),
            page("knowledge/sea/tide-tables.md", "Tables of the tide", &[]),
            moon,
            page("knowledge/sea/tide.md", "Tide", &[]),
            page("knowledge/sea/low-water.md", "Ebb", &[]),
        ]);
        let titles = |q: &str| -> Vec<String> {
            corpus
                .local_search(q, 10)
                .into_iter()
                .map(|i| corpus.pages[i].title.clone())
                .collect()
        };
        assert_eq!(
            titles("TIDE"),
            ["Tide", "Tide log", "Tables of the tide", "Moon"]
        );
        assert_eq!(titles("water low"), ["Ebb"]);
        assert!(titles("  ").is_empty());
    }

    #[test]
    fn records_are_drawn_with_the_subject_they_support() {
        let paths = [
            "knowledge/sky/a.md",
            "projects/lantern/project-lantern.md",
            "evidence/sources/sky/s1.md",
            "evidence/desk/lantern/answer.md",
            "evidence/sources/lonely/s2.md",
            "evidence/catalogue/card.md",
            "self/pace.md",
        ];
        assert_eq!(
            subjects_of(paths.into_iter()),
            [
                "knowledge/sky",
                "projects/lantern",
                "knowledge/sky",
                "projects/lantern",
                "evidence/sources",
                "evidence/catalogue",
                "self",
            ]
        );
        assert_eq!(subject_name("knowledge/game-systems"), "Game systems");
    }

    #[test]
    fn links_join_the_pages_that_are_there() {
        let (a, b, c) = (
            "knowledge/sky/a.md",
            "knowledge/sky/b.md",
            "knowledge/other/c.md",
        );
        let mut other = page(c, "C", &[a]);
        other.aliases = vec!["gamma star".into()];
        let links = [b, c, a, "knowledge/sky/gone.md"];
        let corpus = Corpus::new(&[other, page(b, "B", &[]), page(a, "A", &links)]);
        let at = |path: &str| corpus.by_path(path).unwrap();
        let (a, b, c) = (at(a), at(b), at(c));
        assert_eq!(corpus.out[a], [b, c]);
        assert_eq!(corpus.out[c], [a]);
        assert_eq!(corpus.inc[a], [c]);
        assert_eq!(corpus.neighbours(a), [b, c]);
        assert_eq!(corpus.subjects.len(), 2);
        // A link being written: by slug, path, title or alias.
        for (written, to) in [
            ("b", Some(b)),
            ("knowledge/sky/a.md", Some(a)),
            ("Gamma star", Some(c)),
            ("b#part", Some(b)),
            ("missing", None),
        ] {
            assert_eq!(corpus.resolve(written), to, "{written}");
        }
    }
}
