//! The server's answers in words.

use ahjo_brain_contract::pages::{
    Became, BrainStatus, Citation, Direction, EntityShown, Finding, FoundPage, KeptCleared,
    KeptFiles, NameGroup, NamesListed, PageLine, PageShown, PageVersions, PageWritten,
    PagesChecked, PagesCommitted, PagesFound, PagesPulled, QuestionAnswered, RelationsListed,
    SignsListed, SpanShown, SpanSummed, Statement, TendingShown, UnsupportedClaim, Whose,
};

/// How long a page holds, or that it no longer does.
fn until(page: &PageLine) -> String {
    match (&page.expired_on, &page.expires) {
        (Some(day), _) if page.is_expired => format!(" (expired {day})"),
        (None, _) if page.is_expired => " (expired)".into(),
        (_, Some(day)) => format!(" (until {day})"),
        (_, None) => String::new(),
    }
}

fn said(page: &PageLine) -> &str {
    match page.summary.as_str() {
        "" => &page.title,
        summary => summary,
    }
}

/// A page another names, by the link it uses.
fn linked(target: &str, page: Option<&PageLine>) -> String {
    let Some(page) = page else {
        return format!("[[{target}]]  (missing page)");
    };
    let kind = match page.kind.as_str() {
        "" => String::new(),
        kind => format!("({kind}) "),
    };
    format!("[[{target}]]  {kind}{}{}", said(page), until(page))
}

/// A relationship in words: superseded by.
fn words(relation: &str) -> String {
    relation.replace('_', " ")
}

fn section(title: &str, lines: Vec<String>) -> String {
    match lines.is_empty() {
        true => String::new(),
        false => format!("\n\n--- {title}\n  {}", lines.join("\n  ")),
    }
}

/// The claims with what each rests on, then what the brain does not hold and
/// what was left out.
pub fn answer(answered: &QuestionAnswered) -> String {
    let claims = answered.claims.iter().map(|claim| {
        let sources = claim.sources.iter().map(|source| {
            let (slug, page) = (&source.page.slug, &source.page);
            // On one line, whatever the page's own are.
            let quote: Vec<&str> = source.quote.split_whitespace().collect();
            let (until, said) = (until(page), recorded(source));
            format!("\n  [[{slug}]]{until}  \"{}\"\n    {said}", quote.join(" "))
        });
        format!("{}{}", claim.text, sources.collect::<String>())
    });
    let mut parts: Vec<String> = claims.collect();
    if parts.is_empty() {
        parts.push("The brain does not hold this.".into());
    }
    if !answered.missing.is_empty() {
        parts.push(format!("Not in the brain: {}", answered.missing));
    }
    if !answered.unsupported.is_empty() {
        parts.push(unsupported(&answered.unsupported));
    }
    parts.join("\n\n")
}

fn unsupported(claims: &[UnsupportedClaim]) -> String {
    let lines = (claims.iter())
        .map(|claim| format!("\n  {} ({})", claim.text, claim.why.join("; ")))
        .collect::<String>();
    format!("Left out, as no page bears it out:{lines}")
}

/// What the changes of a span add up to.
pub fn summed(summed: &SpanSummed) -> String {
    let span = &summed.span;
    let day = |day: &Option<String>| day.clone().unwrap_or_default();
    let (from, to) = (day(&span.from), day(&span.to));
    let mut parts = vec![format!("{from} to {to}, {}", span.zone)];
    let words = |stated: &Statement| {
        let quote: Vec<&str> = stated.quote.split_whitespace().collect();
        let gone = if stated.is_there { "" } else { " (deleted)" };
        format!("{}{gone}  \"{}\"", stated.path, quote.join(" "))
    };
    if !summed.changed.is_empty() {
        parts.push("No longer true:".into());
    }
    parts.extend(summed.changed.iter().map(|belief| {
        let was = &belief.was;
        let now = belief.now.as_ref().map_or_else(String::new, |now| {
            format!("\n  now: {}\n    {}", now.text, words(now))
        });
        format!("{}\n    {}{now}", was.text, words(was))
    }));
    if !summed.new.is_empty() {
        parts.push("New:".into());
    }
    parts.extend((summed.new.iter()).map(|new| format!("{}\n    {}", new.text, words(new))));
    if summed.changed.is_empty() && summed.new.is_empty() {
        parts.push(match summed.unsupported.is_empty() {
            true => "There is nothing to say of these days.".into(),
            false => "What was written of these days could not be shown to be true.".into(),
        });
    }
    if !summed.unsupported.is_empty() {
        parts.push(unsupported(&summed.unsupported));
    }
    let read = &summed.read;
    let mut lines = vec![format!("Read: the changed words of {} page(s)", read.pages)];
    let some = |paths: &[String]| {
        let more = paths.len().saturating_sub(NAMED);
        let more = (more > 0).then(|| format!("and {more} more"));
        let named = paths.iter().take(NAMED).cloned().chain(more);
        named.collect::<Vec<_>>().join(", ")
    };
    if !read.cut.is_empty() {
        let (count, paths) = (read.cut.len(), some(&read.cut));
        lines.push(format!(
            "Read only in part, for want of room: {count} page(s): {paths}"
        ));
    }
    if !read.left_out.is_empty() {
        let (count, paths) = (read.left_out.len(), some(&read.left_out));
        lines.push(format!(
            "Not read, for want of room: {count} page(s): {paths}"
        ));
    }
    let others = [
        (read.desk_records, "desk record(s)"),
        (read.inbox, "page(s) in the inbox"),
        (read.unchanged, "page(s) that say what they said"),
        (
            read.reordered,
            "commit(s) that changed a great many pages at once",
        ),
    ];
    let others = others.iter().filter(|(count, _)| *count > 0);
    let others: Vec<String> = others
        .map(|(count, what)| format!("{count} {what}"))
        .collect();
    if !others.is_empty() {
        lines.push(format!("Not read: {}", others.join(", ")));
    }
    parts.push(lines.join("\n"));
    parts.join("\n\n")
}

/// How many pages a line names.
const NAMED: usize = 10;

/// Whose words a source quotes, and when they were said.
fn recorded(source: &Citation) -> String {
    let name = (source.name.iter()).map(|name| format!(" ({name})"));
    let whose = match source.whose {
        Whose::User => "the user's words".into(),
        Whose::Agent => format!("an agent's words{}", name.collect::<String>()),
        Whose::Unknown => "whose words is not known".to_owned(),
    };
    let when = match (&source.said_on, &source.on_page_since) {
        (Some(day), Some(since)) => format!("of {day}, on the page since {since}"),
        (Some(day), None) => format!("of {day}"),
        (None, Some(day)) => format!("nor when; on the page since {day}"),
        (None, None) => "nor when".into(),
    };
    match (source.whose, &source.said_on) {
        (Whose::Unknown, Some(_)) => format!("{when}; {whose}"),
        (Whose::Unknown, None) => format!("{whose}, {when}"),
        (_, Some(_)) => format!("{whose}, {when}"),
        (_, None) => format!(
            "{whose}; {}",
            when.replacen("nor when", "when is not known", 1)
        ),
    }
}

/// A line for each group, as it is read to choose a name from.
pub fn names(listed: &NamesListed) -> String {
    let line = |group: &NameGroup| {
        let names = (group.names.iter()).map(|one| format!("{} {}", one.name, one.pages));
        format!("{}: {}", group.of, names.collect::<Vec<_>>().join(", "))
    };
    (listed.groups.iter().map(line))
        .collect::<Vec<_>>()
        .join("\n")
}

/// What there is to say of a search besides the pages it found; `about` are
/// the names that it was narrowed by.
pub fn of_search(asked: &str, about: &[String], found: &PagesFound) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(covered) = &found.covered {
        notes.push(format!(
            "Searched only the {} of {} pages that go by {} (folder, origin or facet). \
             Leave out --about to search them all.",
            covered.pages,
            covered.of,
            about.join(" and ")
        ));
        if !covered.outside.is_empty() {
            let outside = covered.outside.join(", ");
            notes.push(format!("Close matches outside it: {outside}."));
        }
    }
    if let Some(partial) = &found.partial {
        let why = match partial.was_damaged {
            true => "The search index was damaged and is being made again",
            false => "The search index is being made",
        };
        let (done, of) = (partial.done, partial.of);
        notes.push(format!(
            "{why}: it holds {done} of {of} pages, so more may be found later."
        ));
    }
    notes.extend((found.not_by_meaning.iter()).map(|why| why.text.clone()));
    if !found.unmended.is_empty() {
        notes.push(format!(
            "The spelling of {} could not be checked yet; search again in a moment.",
            found.unmended.join(", ")
        ));
    }
    for renamed in &found.renamed {
        let (word, term) = (&renamed.word, &renamed.term);
        notes.push(format!("{word} is now {term}; searching both."));
    }
    if !found.has_match {
        notes.push(format!(
            "Nothing matches \"{asked}\" closely. Try other words, an alias, or `brain map`."
        ));
    }
    if !found.found.is_empty() && found.found.iter().all(|one| one.coverage < 1.0) {
        notes.push("No result matches all search terms.".into());
    }
    notes
}

pub fn found(one: &FoundPage, is_brief: bool, title_only: bool) -> String {
    let page = &one.page;
    let kind = match page.kind.as_str() {
        "" => &page.collection,
        kind => kind,
    };
    let replaced = match one.superseded_by.as_slice() {
        [] => None,
        by => {
            let by: Vec<String> = by.iter().map(|slug| format!("[[{slug}]]")).collect();
            Some(format!("Superseded by {}", by.join(", ")))
        }
    };
    let (slug, path, said, until) = (&page.slug, &page.path, said(page), until(page));
    let changed = one.changed_on.as_ref();
    if is_brief || title_only {
        let said = if title_only && !page.title.is_empty() {
            &page.title
        } else {
            said
        };
        // A long page's summary seldom says what the part that matches does.
        let part = match &one.section {
            Some(section) if !title_only => {
                let excerpt = one.excerpt.replace(['»', '«'], "");
                let heading = format!("## {section}");
                let words = excerpt.strip_prefix(&heading).unwrap_or(&excerpt);
                format!(" | section \"{section}\": {}", words.trim_start())
            }
            _ => String::new(),
        };
        let weak = if one.is_weak { "(weak) " } else { "" };
        let replaced = replaced.map_or_else(String::new, |replaced| format!(" ({replaced})"));
        let changed = changed.map_or_else(String::new, |day| format!(" (changed {day})"));
        return format!("{slug}  [{kind}]  {path}  {weak}{said}{part}{until}{replaced}{changed}");
    }
    let match_ = if one.is_weak { "Weak match" } else { "Match" };
    let mut lines = vec![format!("{slug}  [{kind}]  {said}{until}"), path.clone()];
    lines.extend(replaced);
    lines.extend(changed.map(|day| format!("Last changed {day}")));
    lines.extend((one.section.iter()).map(|section| format!("Section: {section}")));
    lines.push(format!(
        "{match_}, {:.0}% term coverage",
        one.coverage * 100.0
    ));
    lines.extend(Some(one.excerpt.clone()).filter(|excerpt| !excerpt.is_empty()));
    lines.join("\n    ")
}

pub fn page(asked: &str, shown: &PageShown) -> String {
    let (page, mut text) = (&shown.page, String::new());
    if !shown.others.is_empty() {
        let (count, paths) = (shown.others.len(), shown.others.join(", "));
        text.push_str(&format!("\"{asked}\" matches {count} pages: {paths}\n\n"));
    }
    if page.is_expired {
        let on = (page.expired_on.as_ref()).map_or_else(String::new, |day| format!(" {day}"));
        let from = (shown.expired_from.as_ref())
            .map_or_else(String::new, |from| format!(", moved from {from}"));
        text.push_str(&format!("Expired{on}{from}\n"));
    }
    // Whoever lands on a replaced page learns it first.
    for by in &shown.superseded_by {
        text.push_str(&format!("Superseded by {}\n", linked(&by.slug, Some(by))));
    }
    let holds = if page.is_expired {
        String::new()
    } else {
        until(page)
    };
    text.push_str(&format!("{}{holds}\n", shown.file));
    if !shown.version.is_empty() {
        text.push_str(&format!("version {}\n", shown.version));
    }
    if let Some(part) = &shown.section {
        text.push_str(&format!(
            "section \"{}\", from line {}: {} of the page's {} characters\n",
            part.name,
            part.line + 1,
            part.letters,
            part.of
        ));
    }
    text.push('\n');
    text.push_str(
        match page.is_expired {
            true => shown.text.trim_end().to_owned(),
            false => dated(shown).trim_end().to_owned(),
        }
        .as_str(),
    );
    let relations = (shown.relations.iter())
        .map(|related| {
            // By its slug, whichever of its names the page uses.
            let page = related.page.as_ref();
            let target = linked(page.map_or(&related.target, |page| &page.slug), page);
            format!("{} {target}", words(&related.relation))
        })
        .collect();
    let links = (shown.links.iter())
        .map(|link| linked(&link.target, link.page.as_ref()))
        .collect();
    let linked_from = (shown.linked_from.iter())
        .map(|page| linked(&page.slug, Some(page)))
        .collect();
    text.push_str(&section("relationships", relations));
    text.push_str(&section("links to", links));
    text.push_str(&section("linked from", linked_from));
    text
}

/// The text with each marker as the day its part holds until.
fn dated(shown: &PageShown) -> String {
    let mut dated = shown.dated.iter().peekable();
    (shown.text.split_inclusive('\n').enumerate())
        .map(|(at, line)| match dated.next_if(|part| part.line == at) {
            None => line.to_owned(),
            Some(part) => {
                let indent = &line[..line.len() - line.trim_start_matches(' ').len()];
                let end = &line[line.trim_end_matches(['\r', '\n']).len()..];
                format!("{indent}[until {}]{end}", part.until)
            }
        })
        .collect()
}

pub fn relations(listed: &RelationsListed, direction: Option<Direction>) -> String {
    if listed.relations.is_empty() {
        let which = match direction {
            Some(Direction::Out) => " of its own",
            Some(Direction::In) => " naming it",
            None => "",
        };
        return format!("[[{}]] has no typed relationships{which}.", listed.slug);
    }
    (listed.relations.iter())
        .map(|one| {
            let indent = "  ".repeat(usize::from(one.depth.saturating_sub(1)));
            let relation = words(&one.relation);
            format!(
                "{indent}[[{}]] {relation} [[{}]]  ({})",
                one.from, one.to, one.path
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn entity_line(page: &PageLine) -> String {
    let kind = match page.kind.as_str() {
        "" => &page.collection,
        kind => kind,
    };
    format!(
        "{:<12} {}  [{kind}]  {}{}",
        page.entity,
        page.slug,
        said(page),
        until(page)
    )
}

pub fn entities(listed: &[PageLine], entity: Option<&str>) -> String {
    if listed.is_empty() {
        let of = entity.map_or_else(String::new, |entity| format!(" of type {entity}"));
        return format!(
            "No page declares an Entity{of}. A maintained page declares one with `entity: <type>`."
        );
    }
    listed
        .iter()
        .map(entity_line)
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn entity(name: &str, found: &[EntityShown]) -> String {
    match found {
        [] => format!(
            "No Entity named \"{name}\". Try `brain entity` for the list, or `brain search {name}`."
        ),
        [one] => {
            let page = &one.page;
            let mut text = format!(
                "{}  ({})\n{}\n{}",
                page.title, page.entity, one.file, page.summary
            );
            if !one.names.is_empty() {
                text.push_str(&format!("\nAlso called: {}", one.names.join(", ")));
            }
            let linked_from = (one.linked_from.iter())
                .map(|page| linked(&page.slug, Some(page)))
                .collect();
            text.push_str(&section("pages that link to it", linked_from));
            text
        }
        several => {
            let lines: Vec<String> = (several.iter())
                .map(|one| format!("  {}", entity_line(&one.page)))
                .collect();
            let count = several.len();
            let lines = lines.join("\n");
            format!("\"{name}\" names {count} Entities; ask by slug:\n{lines}")
        }
    }
}

pub fn committed(done: &PagesCommitted) -> String {
    let count = match &done.commit {
        Some(_) => format!("committed {} file(s)", done.files.len()),
        None => "nothing to commit".to_owned(),
    };
    let warnings = (done.warnings.iter()).map(|found| format!("warning: {}", found.text));
    let unpushed = done.unpushed.iter().map(|it| it.text.clone());
    (std::iter::once(count).chain(warnings).chain(unpushed))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `what` was done to a page, and the version it is now.
pub fn written(done: &PageWritten, what: &str) -> String {
    let said = match &done.commit {
        Some(commit) => format!("{what} {} in commit {}", done.path, &commit[..10]),
        None if done.path.is_empty() => what.to_owned(),
        None => format!("nothing to change in {}", done.path),
    };
    let version = (done.version.iter()).map(|version| format!("version {version}"));
    let relinked = (done.relinked.iter())
        .map(|page| format!("{} link(s) rewritten in {}", page.links, page.path));
    let warnings = (done.warnings.iter()).map(|found| format!("warning: {}", found.text));
    (std::iter::once(said)
        .chain(version)
        .chain(relinked)
        .chain(warnings)
        .chain(done.unpushed.iter().map(|it| it.text.clone())))
    .collect::<Vec<_>>()
    .join("\n")
}

pub fn history(listed: &PageVersions) -> String {
    if listed.versions.is_empty() {
        return format!("{} is not committed yet", listed.path);
    }
    let mut at = &listed.path;
    let mut lines = Vec::new();
    for version in &listed.versions {
        if version.path != *at {
            at = &version.path;
            lines.push(format!("  before that it was {at}"));
        }
        let (commit, time) = (&version.commit[..10], &version.time);
        lines.push(format!(
            "{commit}  {time}  {}  {}",
            version.author, version.message
        ));
    }
    lines.join("\n")
}

/// The pages of a span; with `has_commits`, the commits that touched them.
pub fn span(shown: &SpanShown, has_commits: bool) -> String {
    let span = &shown.span;
    let day = |day: &Option<String>| day.clone().unwrap_or_default();
    let (from, to) = (day(&span.from), day(&span.to));
    let mut lines = vec![format!("{from} to {to}, {}", span.zone)];
    if shown.pages.is_empty() {
        lines.push("no page was changed".into());
    }
    lines.extend(shown.pages.iter().map(|page| {
        let became = match page.became {
            Became::Made => "made",
            Became::Changed => "changed",
            Became::Moved => "moved",
            Became::Deleted => "deleted",
            Became::Unknown => "touched",
        };
        let was = (page.moved_from.iter()).map(|from| format!(", from {from}"));
        let desk = if page.is_desk { ", a desk record" } else { "" };
        let changes = match page.commits.len() {
            1 => "1 change".into(),
            many => format!("{many} changes"),
        };
        let was = was.collect::<String>();
        format!("{became:<8} {}  ({changes}{was}{desk})", page.path)
    }));
    if has_commits {
        lines.extend(shown.commits.iter().map(|commit| {
            let by = match &commit.by {
                Some(by) => format!("by {by}"),
                None => "by whom is not known".into(),
            };
            let (hash, time) = (&commit.commit[..10], &commit.time);
            let (author, message) = (&commit.author, &commit.message);
            format!("{hash}  {time}  {by}, in the name of {author}  {message}")
        }));
    }
    if shown.reordered > 0 {
        let commits = shown.reordered;
        lines.push(format!(
            "left out: {commits} commit(s) that changed a great many pages at once"
        ));
    }
    lines.join("\n")
}

pub fn kept(kept: &KeptFiles) -> String {
    let mut lines: Vec<String> = kept.stopped.iter().map(|it| it.text.clone()).collect();
    lines.extend((kept.edits.iter()).map(|edit| {
        format!(
            "an edit of {} was saved into a file that a write had replaced, and is in {}\n    \
             take from it what you need, then: brain kept --discard {}",
            edit.path, edit.file, edit.id
        )
    }));
    lines.push(match kept.others {
        0 => "no other file is kept".to_owned(),
        count => format!(
            "{count} other file(s), {} bytes, as they were committed; brain kept --clear removes them",
            kept.others_bytes
        ),
    });
    lines.join("\n")
}

pub fn signs(listed: &SignsListed) -> String {
    let mut lines: Vec<String> = listed.fault.iter().cloned().collect();
    lines.extend(
        listed
            .unseen
            .iter()
            .map(|what| format!("not looked at: {what}")),
    );
    lines.extend(listed.signs.iter().map(|sign| {
        let since = (sign.since.iter()).map(|day| format!("  since {day}"));
        format!(
            "{}:{}{}  ({})\n    {}\n    > {}",
            sign.page.path,
            sign.line,
            since.collect::<String>(),
            sign.id,
            sign.why,
            sign.text
        )
    }));
    lines.push(match listed.signs.len() {
        0 => "no sign that a page is wrong".into(),
        many => format!("{many} sign(s); brain signs --holds SIGN takes one off that still holds"),
    });
    lines.join("\n")
}

pub fn status(status: &BrainStatus) -> String {
    let unpushed = status.unpushed.iter().map(|it| it.text.clone());
    let needs = !status.kept.stopped.is_empty() || !status.kept.edits.is_empty();
    let kept = needs.then(|| kept(&status.kept));
    let lock = status.lock_fault.clone();
    let meaning = status.meaning_fault.clone();
    let tending = status.tending_fault.clone();
    let taking_out = status.taking_out_fault.clone();
    let lines: Vec<String> = (unpushed.chain(lock).chain(status.maintenance_fault.clone()))
        .chain(kept)
        .chain(meaning)
        .chain(tending)
        .chain(taking_out)
        .chain(status.backup_fault.clone())
        .collect();
    match lines.is_empty() {
        true => "nothing needs you".to_owned(),
        false => lines.join("\n"),
    }
}

pub fn tending(shown: &TendingShown, is_trial: bool) -> String {
    let mut lines = vec![match &shown.at {
        Some(at) => format!("the gardener works each day at {at}"),
        None => "the gardener is off; to turn it on: [brain.gardener] at = \"03:30\" in the \
                 server's file, and restart it"
            .to_owned(),
    }];
    for job in &shown.jobs {
        lines.push(format!("\n{}: {}", job.name, job.does));
        if let Some(why) = &job.idle {
            lines.push(format!("  nothing to do: {why}"));
            continue;
        }
        let Some(last) = &job.last else {
            lines.push("  has not run".to_owned());
            continue;
        };
        lines.push(match (&last.fault, &last.ended) {
            (Some(why), _) => format!("  failed, begun {}: {why}", last.began),
            (None, None) => format!("  works since {}", last.began),
            (None, Some(_)) if is_trial => "  it would do this:".to_owned(),
            (None, Some(ended)) => format!("  ended well {ended}"),
        });
        if last.done.is_empty() && last.ended.is_some() && last.fault.is_none() {
            lines.push("  no page to change".to_owned());
        }
        lines.extend(last.done.iter().map(|page| {
            let parts = page.parts.map(|count| format!("{count} part(s) of "));
            let parts = parts.unwrap_or_default();
            let why = page.why.iter().map(|why| format!(": {why}"));
            let why = why.collect::<String>();
            match page.to == page.path {
                true => format!("  change  {}{why}", page.path),
                false => format!("  move    {parts}{} -> {}{why}", page.path, page.to),
            }
        }));
        lines.extend(
            (last.left.iter()).map(|page| format!("  stays   {}: {}", page.path, page.why)),
        );
        lines.extend(last.told.iter().map(|found| format!("  also    {found}")));
    }
    lines.join("\n")
}

pub fn pulled(pulled: &PagesPulled) -> String {
    let count = match pulled.commits {
        0 => "nothing new on the remote".to_owned(),
        count => format!("pulled {count} commit(s)"),
    };
    let warnings = (pulled.warnings.iter()).map(|found| format!("warning: {}", found.text));
    let unpushed = pulled.unpushed.iter().map(|it| it.text.clone());
    (std::iter::once(count).chain(warnings).chain(unpushed))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn cleared(cleared: &KeptCleared) -> String {
    let removed = format!("removed {} file(s), {} bytes", cleared.files, cleared.bytes);
    let stayed = (cleared.stayed.iter())
        .map(|path| format!("{path}: somebody saved into it meanwhile, so it is kept"));
    (std::iter::once(removed).chain(stayed))
        .collect::<Vec<_>>()
        .join("\n")
}

/// What the check found: the problems, then the warnings somebody can act on,
/// and last the links to files that are gone, which there are many of.
pub fn checked(checked: &PagesChecked) -> String {
    let (gone, others): (Vec<_>, Vec<_>) =
        (checked.warnings.iter()).partition(|found| found.text.ends_with(", which does not exist"));
    let problems = checked.problems.iter().map(|found| found.text.clone());
    let warned = |found: &&Finding| format!("warning: {}", found.text);
    let heading = format!("{} link(s) to files that are gone:", gone.len());
    let count = match checked.problems.len() {
        0 => "ok".to_owned(),
        count => format!("{count} problem(s)"),
    };
    let count = match (others.len(), gone.len()) {
        (0, 0) => count,
        (others, 0) => format!("{count}, {others} warning(s)"),
        (others, gone) => {
            format!("{count}, {others} warning(s), {gone} link(s) to files that are gone")
        }
    };
    (problems.chain(others.iter().map(warned)))
        .chain((!gone.is_empty()).then_some(heading))
        .chain(gone.iter().map(|found| format!("  {}", found.text)))
        .chain([count])
        .collect::<Vec<_>>()
        .join("\n")
}
