//! The engine's answers as the contract says them.

use std::sync::Arc;

use ahjo_brain_contract::pages as wire;
use ahjo_brain_engine::{
    Brain, Changed, Changes, Direction, Entity, Filed, Finding, Kept, Link, Mark, New, NotReady,
    Page, Partial, Recent, Results, Search, Shown, Step, Stopped, Unpushed, Version, Worked,
    Written,
};

pub fn line(page: &Page) -> wire::PageLine {
    wire::PageLine {
        slug: page.slug.clone(),
        path: page.path.clone(),
        collection: page.collection.clone(),
        kind: page.kind.clone(),
        title: page.title.clone(),
        summary: page.summary.clone(),
        entity: page.entity.clone(),
        expires: page.expires.clone(),
        is_expired: page.is_archived,
        expired_on: page.expired_on.clone(),
    }
}

pub fn lines(pages: &[Arc<Page>]) -> Vec<wire::PageLine> {
    pages.iter().map(|page| line(page)).collect()
}

pub fn shown(shown: Shown) -> wire::PageShown {
    let page = |link: &Link| link.page.as_deref().map(line);
    wire::PageShown {
        page: line(&shown.page),
        file: shown.file.display().to_string(),
        text: shown.text,
        front_lines: shown.page.front_lines,
        version: shown.version,
        dated: (shown.page.parts.iter())
            .map(|part| wire::DatedPart {
                line: part.line,
                until: part.until.clone(),
            })
            .collect(),
        expired_from: shown.page.expired_from.clone(),
        others: shown.others,
        superseded_by: lines(&shown.superseded_by),
        relations: (shown.relations.iter())
            .map(|(relation, link)| wire::RelatedPage {
                relation: (*relation).to_owned(),
                page: page(link),
                target: link.target.clone(),
            })
            .collect(),
        links: (shown.links.iter())
            .map(|link| wire::LinkedPage {
                page: page(link),
                target: link.target.clone(),
                written: link.written.clone(),
            })
            .collect(),
        linked_from: lines(&shown.linked_from),
    }
}

pub fn written(brain: &Brain, done: Written) -> wire::PageWritten {
    wire::PageWritten {
        path: done.path,
        version: done.version,
        commit: done.committed.commit,
        files: done.committed.files,
        relinked: (done.relinked.into_iter())
            .map(|(path, links)| wire::RelinkedPage { path, links })
            .collect(),
        problems: findings(done.committed.checked.problems),
        warnings: findings(done.committed.checked.warnings),
        unpushed: brain.unpushed().map(unpushed),
    }
}

pub fn new(kind: String, subject: String, title: String, about: wire::NewFields) -> New {
    New {
        kind,
        subject,
        title,
        summary: about.summary.unwrap_or_default(),
        facets: about.facets,
        aliases: about.aliases,
        origin: about.origin.unwrap_or_default(),
        expires: about.expires,
    }
}

pub fn version(version: Version) -> wire::PageVersion {
    wire::PageVersion {
        commit: version.commit,
        time: version.time,
        author: version.author,
        message: version.message,
        path: version.path,
    }
}

pub fn kept(kept: Vec<Kept>, stopped: Vec<Stopped>) -> wire::KeptFiles {
    let (edits, others): (Vec<Kept>, Vec<Kept>) = kept.into_iter().partition(|kept| kept.is_edit);
    wire::KeptFiles {
        edits: (edits.into_iter())
            .map(|kept| wire::KeptEdit {
                id: kept.id,
                path: kept.path,
                file: kept.file.display().to_string(),
                bytes: kept.bytes,
            })
            .collect(),
        stopped: (stopped.into_iter())
            .map(|stopped| wire::StoppedWrite {
                text: stopped.told(),
                id: stopped.id,
                paths: stopped.paths,
                message: stopped.message,
            })
            .collect(),
        others: others.len(),
        others_bytes: others.iter().map(|kept| kept.bytes).sum(),
    }
}

pub fn unpushed(unpushed: Unpushed) -> wire::Unpushed {
    wire::Unpushed {
        text: unpushed.told(),
        since: unpushed.since(),
        behind: unpushed.is_behind,
    }
}

pub fn search(asked: wire::PageSearch) -> Search {
    Search {
        words: asked.words,
        kind: asked.kind,
        facet: asked.facet,
        collection: asked.collection,
        is_archive: asked.expired,
        limit: asked.limit,
    }
}

pub fn found(results: Results) -> wire::PagesFound {
    wire::PagesFound {
        has_match: results.found.iter().any(|found| !found.is_weak),
        found: (results.found.into_iter())
            .map(|found| wire::FoundPage {
                page: line(&found.page),
                section: found.section,
                excerpt: found.excerpt,
                is_weak: found.is_weak,
                coverage: found.coverage,
                superseded_by: found.superseded_by,
            })
            .collect(),
        renamed: (results.renamed.into_iter())
            .map(|(word, term)| wire::RenamedWord { word, term })
            .collect(),
        unmended: results.unmended,
        partial: results.partial.map(partial),
        not_by_meaning: results.not_by_meaning.map(|why| {
            let text = why.told();
            let (done, of, fault) = match why {
                NotReady::Building { done, of } => (done, of, None),
                NotReady::Failed(why) => (0, 0, Some(why)),
            };
            wire::NotByMeaning {
                done,
                of,
                fault,
                text,
            }
        }),
    }
}

pub fn worked(worked: Worked) -> wire::DaysListed {
    let days = worked.days.into_iter().map(|day| wire::DayWorked {
        day: day.day,
        pages: day.pages,
    });
    wire::DaysListed {
        days: days.collect(),
        reordered: worked.reordered,
    }
}

pub fn recent(recent: Recent) -> wire::CommitListed {
    wire::CommitListed {
        commit: recent.commit,
        time: recent.time,
        author: recent.author,
        message: recent.message,
        pages: lines(&recent.pages),
    }
}

pub fn filed(filed: Filed) -> wire::FiledPage {
    wire::FiledPage {
        path: filed.path,
        title: filed.title,
        origin: filed.origin,
        time: filed.time,
        to: filed.to,
        is_moved: filed.is_moved,
    }
}

fn partial(partial: Partial) -> wire::PartialIndex {
    wire::PartialIndex {
        done: partial.done,
        of: partial.of,
        was_damaged: partial.was_damaged,
    }
}

pub fn mark(asked: wire::PageMark) -> Mark {
    Mark {
        index: asked.index,
        change: asked.change,
    }
}

pub fn synced(changes: Changes) -> wire::PagesSynced {
    wire::PagesSynced {
        is_whole: changes.is_whole,
        pages: changes.pages.into_iter().map(changed).collect(),
        gone: changes.gone,
        inbox: changes.inbox,
        mark: wire::PageMark {
            index: changes.mark.index,
            change: changes.mark.change,
        },
        has_more: changes.has_more,
        partial: changes.partial.map(partial),
    }
}

fn changed(changed: Changed) -> wire::SyncedPage {
    wire::SyncedPage {
        page: line(&changed.page),
        aliases: changed.page.aliases.clone(),
        origin: changed.page.origin.clone(),
        updated: changed.page.updated.clone(),
        modified: changed.modified,
        words: changed.page.words,
        is_record: changed.is_record,
        is_inbox: changed.is_inbox,
        links: changed.links,
    }
}

pub fn direction(asked: Option<wire::Direction>) -> Direction {
    match asked {
        Some(wire::Direction::Out) => Direction::Out,
        Some(wire::Direction::In) => Direction::In,
        None => Direction::Both,
    }
}

pub fn step(step: Step) -> wire::Relationship {
    wire::Relationship {
        from: step.from,
        relation: step.relation.name().to_owned(),
        to: step.to,
        path: step.path,
        depth: step.depth,
    }
}

pub fn entity(entity: Entity) -> wire::EntityShown {
    wire::EntityShown {
        page: line(&entity.page),
        file: entity.file.display().to_string(),
        names: entity.names,
        linked_from: lines(&entity.linked_from),
    }
}

pub fn findings(found: Vec<Finding>) -> Vec<wire::Finding> {
    (found.into_iter())
        .map(|Finding { paths, text }| wire::Finding { paths, text })
        .collect()
}
