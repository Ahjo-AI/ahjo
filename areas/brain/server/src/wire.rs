//! The engine's answers as the contract says them.

use std::sync::Arc;

use ahjo_brain_contract::pages as wire;
use ahjo_brain_engine::{
    Brain, Changed, Changes, Commit, Days, Direction, Entity, Filed, Finding, Kept, Link, Mark,
    Names, New, NotReady, Page, Partial, Recent, Results, Search, Section, Shown, Sign, SignKind,
    Span, Spanned, Step, Stopped, Then, Unpushed, Version, Whose, Worked, Written, signer,
};
use ahjo_core::Error;
use ahjo_node_kit::mcp::is_chat_name;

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
        section: None,
    }
}

/// Only the `part` of the page: neither the version a whole page is written
/// from, nor what the rest of it names.
pub fn shown_section(whole: Shown, part: Section<'_>) -> wire::PageShown {
    let line = whole.text[..part.at].lines().count();
    let lines = line..line + part.text.lines().count();
    let of = whole.text.chars().count();
    let whole = shown(whole);
    wire::PageShown {
        text: part.text.to_owned(),
        front_lines: 0,
        version: String::new(),
        dated: (whole.dated.into_iter())
            .filter(|dated| lines.contains(&dated.line))
            .map(|dated| wire::DatedPart {
                line: dated.line - line,
                ..dated
            })
            .collect(),
        relations: Vec::new(),
        links: Vec::new(),
        linked_from: Vec::new(),
        section: Some(wire::ShownSection {
            name: part.name.to_owned(),
            line,
            letters: part.text.chars().count(),
            of,
        }),
        ..whole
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
        about: asked.about,
        collection: asked.collection,
        is_archive: asked.expired,
        limit: asked.limit,
    }
}

/// `changed_on` has the day of each page found.
pub fn found(results: Results, changed_on: Vec<Option<String>>) -> wire::PagesFound {
    wire::PagesFound {
        has_match: results.found.iter().any(|found| !found.is_weak),
        found: (results.found.into_iter().zip(changed_on))
            .map(|(found, changed_on)| wire::FoundPage {
                page: line(&found.page),
                section: found.section,
                excerpt: found.excerpt,
                is_weak: found.is_weak,
                coverage: found.coverage,
                superseded_by: found.superseded_by,
                changed_on,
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
        covered: results.covered.map(|covered| wire::Covered {
            pages: covered.pages,
            of: covered.of,
            outside: covered.outside,
        }),
    }
}

pub fn names(groups: Vec<Names>) -> wire::NamesListed {
    let counted = |(name, pages)| wire::CountedName { name, pages };
    let group = |(of, names): (_, Vec<_>)| wire::NameGroup {
        of,
        names: names.into_iter().map(counted).collect(),
    };
    wire::NamesListed {
        groups: groups.into_iter().map(group).collect(),
    }
}

pub fn worked(zone: String, worked: Worked) -> wire::DaysListed {
    let days = worked.days.into_iter().map(|day| wire::DayWorked {
        day: day.day,
        pages: day.pages,
        gone: day.gone,
    });
    wire::DaysListed {
        zone,
        days: days.collect(),
        reordered: worked.reordered,
    }
}

pub fn days(span: &wire::DaySpan) -> Days<'_> {
    Days {
        from: span.from.as_deref(),
        to: span.to.as_deref(),
        zone: &span.zone,
    }
}

/// `span` with the pages' texts if `has_texts`; `chats` are the names a
/// commit may be signed with.
pub fn span(span: Span, has_texts: bool, chats: &[String]) -> wire::SpanShown {
    let page = |page: Spanned| {
        let (before, after) = (page.before, page.after);
        let was = before.as_ref().map(|then| &then.path);
        let is = after.as_ref().map(|then| &then.path);
        let moved_from = was.filter(|was| is.is_some_and(|is| is != *was)).cloned();
        let became = match (&before, &after) {
            (_, None) => wire::Became::Deleted,
            (None, _) => wire::Became::Made,
            _ if moved_from.is_some() => wire::Became::Moved,
            _ => wire::Became::Changed,
        };
        let last = after.as_ref().or(before.as_ref());
        let text = |then: Option<Then>| then.filter(|_| has_texts).map(|then| then.text);
        wire::SpannedPage {
            path: page.path,
            title: last.map(|then| then.title.clone()).unwrap_or_default(),
            became,
            moved_from,
            is_desk: last.is_some_and(|then| then.origin == DESK),
            commits: page.commits,
            before: text(before),
            after: text(after),
        }
    };
    let commit = |commit: Commit| wire::SpannedCommit {
        by: by(&commit, chats),
        commit: commit.commit,
        time: commit.time,
        day: commit.day,
        author: commit.author,
        message: commit.message,
    };
    wire::SpanShown {
        span: wire::DaySpan {
            from: Some(span.from),
            to: Some(span.to),
            zone: span.zone,
        },
        pages: span.pages.into_iter().map(page).collect(),
        commits: span.commits.into_iter().map(commit).collect(),
        reordered: span.reordered,
    }
}

/// What a page that Ahjo Desk wrote has as its origin.
pub const DESK: &str = "desk";

/// Whether `name` is a chat's that `chats` let in, or one Swarm passes on.
fn is_chat(name: &str, chats: &[String]) -> bool {
    is_chat_name(name) || chats.iter().any(|chat| chat == name)
}

/// The words `quote` of `page`, with what the brain records of them.
pub fn citation(
    brain: &Brain,
    page: &Page,
    quote: String,
    chats: &[String],
) -> Result<wire::Citation, Error> {
    let account = std::env::var("USER").ok();
    let is_chat = |name: &str| is_chat(name, chats);
    let said = brain.said(&page.path, &quote, &is_chat, account.as_deref())?;
    Ok(wire::Citation {
        page: line(page),
        quote,
        said_on: said.on,
        on_page_since: said.on_page_since,
        whose: match said.whose {
            Whose::User => wire::Whose::User,
            Whose::Agent => wire::Whose::Agent,
            Whose::Unknown => wire::Whose::Unknown,
        },
        name: said.name,
    })
}

/// Who a commit says made it: the chat whose name its subject ends in, as
/// `ahjo_brain_engine::By` writes it, the agent's session of its trailer, or
/// its co-authors. A subject may end in brackets for other reasons, so only a
/// chat's name counts.
fn by(commit: &Commit, chats: &[String]) -> Option<String> {
    let signed = signer(&commit.message, &|name| is_chat(name, chats));
    let co_authors = || Some(commit.co_authors.join(", ")).filter(|names| !names.is_empty());
    (signed.map(str::to_owned))
        .or_else(|| commit.agent.clone())
        .or_else(co_authors)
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

pub fn sign(sign: Sign) -> wire::Sign {
    wire::Sign {
        id: sign.id,
        kind: match sign.kind {
            SignKind::Gone => wire::SignKind::Gone,
            SignKind::NewerRound => wire::SignKind::NewerRound,
        },
        page: line(&sign.page),
        line: sign.line,
        text: sign.text,
        target: sign.target,
        why: sign.why,
        since: sign.since,
    }
}

pub fn findings(found: Vec<Finding>) -> Vec<wire::Finding> {
    (found.into_iter())
        .map(|Finding { paths, text }| wire::Finding { paths, text })
        .collect()
}
