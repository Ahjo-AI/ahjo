//! What changed in the pages since an app last read them, so that it keeps
//! them itself and asks for no more than that.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::params;

use crate::index::View;
use crate::page::Page;
use crate::search::Partial;

/// How many changes one answer gives.
const MOST: usize = 5000;

/// How far a reader has read: through a change of one index.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mark {
    pub index: String,
    pub change: i64,
}

#[derive(Debug, Default)]
pub struct Changes {
    /// Whether these are from the beginning: what the reader kept is not of
    /// this index, and counts no more.
    pub is_whole: bool,
    /// Those that came or changed, each as it is now.
    pub pages: Vec<Changed>,
    /// The paths of those that are gone.
    pub gone: Vec<String>,
    /// The folder of the pages that wait for a place, where there is one.
    pub inbox: Option<String>,
    /// What to ask from next.
    pub mark: Mark,
    /// There are more after these.
    pub has_more: bool,
    /// The index does not hold every page yet, so others will come.
    pub partial: Option<Partial>,
}

#[derive(Debug)]
pub struct Changed {
    pub page: Arc<Page>,
    /// Whether it is kept as it was received, and not written anew.
    pub is_record: bool,
    /// Whether it waits for somebody to give it a place.
    pub is_inbox: bool,
    /// When its file was last written, in nanoseconds since 1970.
    pub modified: u64,
    /// The paths of the pages it links to, each once and never its own.
    pub links: Vec<String>,
}

impl View {
    /// What changed after `mark`, or everything when it is no mark of this
    /// index.
    pub fn since(&self, mark: &Mark) -> rusqlite::Result<Changes> {
        // An index that was put back from a copy is behind its readers.
        let is_whole = mark.index != self.db.id || mark.change > self.change;
        let after = if is_whole { 0 } else { mark.change };
        // What is later than this view is for the next time.
        let found: Vec<(String, i64)> = self.db.read(|db| {
            let mut found = db.prepare_cached(
                "SELECT * FROM (SELECT place, change FROM item \
                                WHERE change > ?1 AND change <= ?2 ORDER BY change LIMIT ?3) \
                 UNION ALL \
                 SELECT * FROM (SELECT place, change FROM absent \
                                WHERE change > ?1 AND change <= ?2 ORDER BY change LIMIT ?3) \
                 ORDER BY change LIMIT ?3",
            )?;
            let rows = found.query_map(params![after, self.change, MOST as i64 + 1], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?;
            rows.collect()
        })?;
        let mut changes = Changes {
            is_whole,
            has_more: found.len() > MOST,
            partial: self.partial.clone(),
            inbox: self.moment.policy.inbox.clone(),
            mark: Mark {
                index: self.db.id.clone(),
                change: self.change,
            },
            ..Changes::default()
        };
        for (place, change) in found.into_iter().take(MOST) {
            if changes.has_more {
                changes.mark.change = change;
            }
            // One whose new text is still to be written is as its file is, and
            // one that does not read says why.
            match self.moment.pages.at(&place) {
                Some(page) => changes.pages.push(self.changed(page)),
                None => changes.gone.push(place),
            }
        }
        Ok(changes)
    }

    fn changed(&self, page: &Arc<Page>) -> Changed {
        let mut links: Vec<String> = Vec::new();
        for to in (page.links.iter()).filter_map(|link| self.moment.pages.linked(link)) {
            if to.path != page.path && !links.contains(&to.path) {
                links.push(to.path.clone());
            }
        }
        let modified = (self.moment.files.read(&page.path)).and_then(|read| read.modified().1);
        let modified = modified.and_then(|at: SystemTime| at.duration_since(UNIX_EPOCH).ok());
        Changed {
            is_record: page.is_record(&self.moment.policy),
            is_inbox: self.moment.policy.is_inbox(&page.path),
            page: page.clone(),
            modified: modified.map_or(0, |at| at.as_nanos() as u64),
            links,
        }
    }
}
