//! The Ahjo Brain this node is connected to ([`ahjo_node_kit::connection`]):
//! its server reads, searches and writes, and this says its answers as the
//! node's own commands always have.

use ahjo_brain_contract::pages::{
    BASE_REQUIRED, ChangeList, DayList, DaysListed, FiledList, FiledListed, PAGE_CHANGED,
    PAGE_EDITED, PAGE_EXISTS, PageDelete, PageHistory, PageLine, PageMark, PageSearch, PageShow,
    PageShown, PageSync, PageVersion, PageWrite, PageWritten, PagesFound, PagesSynced,
    UNKNOWN_PAGE,
};
use ahjo_brain_contract::{
    BAD_REQUEST, CHECK_REFUSED, Change, Collection, Commit, Found, Link, Listed, NO_SERVER, Page,
    PageRef,
};
use ahjo_core::{Error, TypedCommand};
use ahjo_node_kit::product::Instance;
use axum::http::StatusCode;
use std::collections::BTreeMap;

use super::refusal::Refusal;
use super::{Precondition, Saved, Searched};

/// How many pages a search asks for, and how many versions a page tells of.
const RESULTS: usize = 50;
const VERSIONS: usize = 20;

pub struct Server(pub Instance);

impl Server {
    async fn ask<C: TypedCommand>(&self, asked: &C) -> Result<C::Output, Refusal> {
        self.0.call(asked).await.map_err(Refusal::from)
    }

    pub async fn search(&self, query: &str) -> Result<Searched, Refusal> {
        let asked = PageSearch {
            words: query.to_owned(),
            limit: Some(RESULTS),
            ..PageSearch::default()
        };
        Ok(searched(self.ask(&asked).await?))
    }

    async fn show(&self, path: &str) -> Result<PageShown, Refusal> {
        let asked = PageShow {
            page: path.to_owned(),
            section: None,
        };
        let shown = self.ask(&asked).await?;
        match shown.page.path == path {
            true => Ok(shown),
            false => Err(Refusal::new(StatusCode::NOT_FOUND, "No such page")),
        }
    }

    async fn versions(&self, path: &str, limit: usize) -> Result<Vec<Commit>, Refusal> {
        let asked = PageHistory {
            page: path.to_owned(),
            limit: Some(limit),
        };
        let versions = self.ask(&asked).await?.versions;
        Ok(versions.into_iter().map(commit).collect())
    }

    pub async fn page(&self, path: &str) -> Result<Page, Refusal> {
        // The text is read last: with a commit that came in between it would
        // be old, and an editor would write it over that commit unawares.
        let (history, history_error) = match self.versions(path, VERSIONS).await {
            Ok(history) => (history, None),
            Err(refusal) => (Vec::new(), Some(refusal.message)),
        };
        let shown = self.show(path).await?;
        let last = history.first().cloned().unwrap_or_default();
        let front: usize = (shown.text.split_inclusive('\n'))
            .take(shown.front_lines)
            .map(str::len)
            .sum();
        let (front, body) = shown.text.split_at(front);
        let mut related: Vec<PageRef> = (shown.links.iter())
            .filter_map(|link| link.page.as_ref())
            .chain(&shown.linked_from)
            .filter(|page| page.path != path)
            .map(reference)
            .collect();
        related.sort_by_key(|page| (page.title.to_lowercase(), page.path.clone()));
        related.dedup_by(|a, b| a.path == b.path);
        let links = (shown.links.iter()).flat_map(|link| {
            (link.written.iter()).map(|written| Link {
                target: written.clone(),
                page: link.page.as_ref().map(reference),
            })
        });
        Ok(Page {
            front: front.to_owned(),
            body: body.to_owned(),
            links: links.collect(),
            related,
            backlinks: shown.linked_from.iter().map(reference).collect(),
            path: shown.page.path,
            file: shown.file,
            title: shown.page.title,
            kind: shown.page.kind,
            summary: shown.page.summary,
            updated: last.time,
            author: last.author,
            history,
            history_error,
        })
    }

    /// The version of the page that `base`, its newest commit as the caller
    /// read it, stands for. The page is read first: one that changes
    /// meanwhile has another commit then, or another version.
    async fn version(&self, path: &str, base: &str) -> Result<String, Refusal> {
        let shown = self.show(path).await?;
        let newest = self.versions(path, 1).await?;
        match newest.first().is_some_and(|newest| newest.hash == base) {
            true => Ok(shown.version),
            false => Err(Refusal::new(
                StatusCode::CONFLICT,
                format!("{path} has changed since commit {base}; read it again"),
            )),
        }
    }

    pub async fn save(
        &self,
        path: &str,
        text: &str,
        message: String,
        precondition: Precondition,
    ) -> Result<Saved, Refusal> {
        let mut asked = PageWrite {
            path: path.to_owned(),
            text: text.to_owned(),
            message,
            ..PageWrite::default()
        };
        match precondition {
            Precondition::New => asked.new = true,
            Precondition::Replace => asked.replace = true,
            Precondition::Base(base) => asked.base = Some(self.version(path, &base).await?),
            Precondition::None => {}
        }
        let written = passed(self.ask(&asked).await?)?;
        Ok(Saved {
            committed: written.commit.is_some(),
            commit: self.made(&written).await?,
            path: written.path,
        })
    }

    pub async fn delete(
        &self,
        path: &str,
        message: &str,
        base: Option<&str>,
    ) -> Result<(String, Commit), Refusal> {
        let base = match base {
            Some(base) => Some(self.version(path, base).await?),
            None => None,
        };
        let asked = PageDelete {
            page: path.to_owned(),
            message: message.to_owned(),
            base,
            local: false,
        };
        let written = passed(self.ask(&asked).await?)?;
        let commit = self.made(&written).await?;
        Ok((written.path, commit))
    }

    /// The commit a write made, or the page's newest when it made none. The
    /// caller saves its next text over the commit named, so one that somebody
    /// made since then is not: then none is.
    async fn made(&self, written: &PageWritten) -> Result<Commit, Refusal> {
        let versions = self.versions(&written.path, VERSIONS).await?;
        let mut versions = versions.into_iter();
        Ok(match &written.commit {
            Some(hash) => versions
                .find(|version| version.hash == *hash)
                .unwrap_or_else(|| Commit {
                    hash: hash.clone(),
                    ..Commit::default()
                }),
            None => {
                let now = self.show(&written.path).await?.version;
                match written.version.as_ref() == Some(&now) {
                    true => versions.next().unwrap_or_default(),
                    false => Commit::default(),
                }
            }
        })
    }

    pub async fn synced(&self, after: PageMark) -> Result<PagesSynced, Refusal> {
        self.ask(&PageSync { after }).await
    }

    pub async fn worked(&self) -> Result<DaysListed, Refusal> {
        self.ask(&DayList::default()).await
    }

    pub async fn filed(&self) -> Result<FiledListed, Refusal> {
        self.ask(&FiledList {}).await
    }

    pub async fn changes(&self, limit: usize) -> Result<Vec<Change>, Refusal> {
        let asked = ChangeList { limit: Some(limit) };
        let changes = self.ask(&asked).await?.changes;
        Ok((changes.into_iter())
            .map(|change| Change {
                pages: change.pages.iter().map(reference).collect(),
                commit: Commit {
                    hash: change.commit,
                    time: change.time,
                    author: change.author,
                    message: change.message,
                },
            })
            .collect())
    }

    /// Every page, a part of them at a time.
    async fn pages(&self) -> Result<Vec<(PageLine, Option<String>)>, Refusal> {
        let mut pages = BTreeMap::new();
        let mut after = PageMark::default();
        loop {
            let synced = self.synced(after).await?;
            for page in synced.pages {
                pages.insert(page.page.path.clone(), (page.page, page.updated));
            }
            for path in synced.gone {
                pages.remove(&path);
            }
            after = synced.mark;
            if !synced.has_more {
                return Ok(pages.into_values().collect());
            }
        }
    }

    pub async fn collections(&self) -> Result<Vec<Collection>, Refusal> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for (page, _) in self.pages().await? {
            *counts.entry(page.collection).or_default() += 1;
        }
        Ok((counts.into_iter())
            .filter(|(name, _)| !name.is_empty())
            .map(|(name, pages)| Collection { name, pages })
            .collect())
    }

    pub async fn collection(&self, name: &str) -> Result<Vec<Listed>, Refusal> {
        let pages = self.pages().await?;
        let found: Vec<Listed> = (pages.into_iter())
            .filter(|(page, _)| page.collection == name)
            .map(|(page, updated)| Listed {
                page: reference(&page),
                updated: updated.unwrap_or_default(),
                author: String::new(),
            })
            .collect();
        match found.is_empty() {
            true => Err(Refusal::new(StatusCode::NOT_FOUND, "No such collection")),
            false => Ok(found),
        }
    }
}

/// What was written, unless the brain's check refused it.
fn passed(written: PageWritten) -> Result<PageWritten, Refusal> {
    if written.problems.is_empty() {
        return Ok(written);
    }
    let found: Vec<&str> = (written.problems.iter())
        .map(|problem| problem.text.as_str())
        .collect();
    Err(Refusal::coded(
        StatusCode::UNPROCESSABLE_ENTITY,
        CHECK_REFUSED,
        found.join("\n"),
    ))
}

fn commit(version: PageVersion) -> Commit {
    Commit {
        hash: version.commit,
        time: version.time,
        author: version.author,
        message: version.message,
    }
}

fn reference(page: &PageLine) -> PageRef {
    PageRef {
        path: page.path.clone(),
        title: page.title.clone(),
        kind: page.kind.clone(),
    }
}

/// What the brain's engine or its server refused, as these commands say it.
impl From<Error> for Refusal {
    fn from(error: Error) -> Refusal {
        let status = match error.code.as_str() {
            NO_SERVER => {
                let away = StatusCode::SERVICE_UNAVAILABLE;
                return Refusal::coded(away, NO_SERVER, error.message);
            }
            UNKNOWN_PAGE => StatusCode::NOT_FOUND,
            PAGE_CHANGED | PAGE_EDITED | PAGE_EXISTS => StatusCode::CONFLICT,
            BASE_REQUIRED => StatusCode::PRECONDITION_REQUIRED,
            BAD_REQUEST => StatusCode::BAD_REQUEST,
            "wrong_server" | "no_instance" | "too_far_apart" | "older_server" => {
                StatusCode::SERVICE_UNAVAILABLE
            }
            _ => StatusCode::BAD_GATEWAY,
        };
        Refusal::new(status, error.message)
    }
}

/// What the brain's server found, as this node's commands say it.
fn searched(answer: PagesFound) -> Searched {
    let is_cut = answer.found.len() == RESULTS;
    let found = answer.found.into_iter().map(|found| Found {
        snippet: found.excerpt.replace(['»', '«'], ""),
        path: found.page.path,
        title: found.page.title,
        kind: found.page.kind,
        collection: found.page.collection,
        summary: found.page.summary,
        is_weak: found.is_weak,
    });
    Searched {
        found: found.collect(),
        is_cut,
        partial: answer.partial,
        unmended: answer.unmended,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_brain_contract::pages::FoundPage;

    /// A page that only holds the words is not passed on as a match
    /// (ahjo-8bkl).
    #[test]
    fn a_weak_lead_is_passed_on_as_one() {
        let page = |is_weak| FoundPage {
            is_weak,
            ..FoundPage::default()
        };
        let answer = PagesFound {
            found: vec![page(false), page(true)],
            ..PagesFound::default()
        };
        let weak: Vec<bool> = (searched(answer).found.iter())
            .map(|found| found.is_weak)
            .collect();
        assert_eq!(weak, [false, true]);
    }

    /// Nothing found for a misspelt word is not the whole truth while the
    /// brain cannot check spellings (ahjo-olvo).
    #[test]
    fn words_whose_spelling_could_not_be_checked_are_passed_on() {
        let answer = PagesFound {
            unmended: vec!["keell".into()],
            ..PagesFound::default()
        };
        assert_eq!(searched(answer).unmended, ["keell"]);
    }
}
