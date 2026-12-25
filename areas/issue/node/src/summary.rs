//! What a chat gets of `issue_show` and `issue_search` when it does not ask
//! for all of it. An epic was 28 KB, most of it 21 relatives whole and one
//! long text; a search was 21 KB, a hundred lines of which a chat reads the
//! first few (ahjo-k1dq.14).

use ahjo_issue_contract::commands::{
    IssueComment, IssueMatch, IssueShown, IssueStands, IssueSummary, ItemSummary, Relative,
    SHOWN_COMMENTS,
};
use ahjo_issue_contract::{Item, Relation, TextPart, list::short as short_reference};
use ahjo_node_kit::mcp::{cut, cut_markdown, shortened};

/// Matches a chat gets at a time when it names no limit, as it gets sessions.
pub const MATCHES: u32 = 20;
/// The longest title in a list, in characters: most are whole.
const TITLE: usize = 100;
/// A text this long is given whole.
const BODY: usize = 2_500;
/// Of a longer one, what is given of its description and of each part after.
const DESCRIPTION: usize = 1_200;
const PART: usize = 500;
/// Relatives given when no limit is named; comments are then only counted.
const FAMILY: usize = 10;
/// Of each comment, what is given of it.
const COMMENT: usize = 300;

/// Shortens `items` to what tells them apart, and says what went.
pub fn matches(items: &mut [IssueMatch], is_more: bool) -> Option<String> {
    let mut is_short = false;
    for IssueMatch { item, .. } in items {
        is_short |= item.parent.take().is_some()
            | !std::mem::take(&mut item.blocked_by).is_empty()
            | !std::mem::take(&mut item.assignees).is_empty()
            | (item.title.chars().count() > TITLE);
        item.title = cut(&item.title, TITLE);
    }
    let short = "assignees, parents, blockers and the ends of long titles: full";
    shortened(
        [
            is_more.then(|| "more matches: next_cursor as cursor, or limit".to_owned()),
            is_short.then(|| short.to_owned()),
        ]
        .into_iter()
        .flatten(),
    )
}

/// `stands` in short, with at most `limit` relatives and as many comments.
pub fn issue(stands: IssueStands, limit: Option<usize>) -> IssueSummary {
    let IssueStands { shown, standing } = stands;
    let mut short = short(shown, limit, limit, None);
    short.standing = standing;
    short
}

/// What a change to an issue did that its summary shows.
#[derive(Default)]
pub struct Change {
    /// The fields an edit gave.
    pub edited: Vec<String>,
    /// The other end of a link just made, as the call named it.
    pub linked: Option<String>,
    /// Whether it added a comment, which is then shown.
    pub is_comment: bool,
}

/// `shown`, just changed, in short. The rest is `issue_show`'s to give: the
/// same call again would make the change again.
pub fn changed(shown: IssueShown, change: Change) -> IssueSummary {
    let comments = change.is_comment.then_some(1);
    let mut short = short(shown, None, comments, change.linked.as_deref());
    short.edited = change.edited;
    short.shortened = (short.shortened).map(|left_out| format!("by issue_show: {left_out}"));
    short
}

/// `shown` with at most `relatives` of its family, `linked` before the rest,
/// and its latest `comments`.
fn short(
    shown: IssueShown,
    relatives: Option<usize>,
    comments: Option<usize>,
    linked: Option<&str>,
) -> IssueSummary {
    let (limit, given) = (relatives, comments);
    let (item, mut comments) = (shown.item, shown.comments);
    let mut left_out = Vec::new();

    let length = item.body.chars().count();
    let body = body(&item, length);
    if body != item.body {
        left_out.push(format!(
            "the text is cut, {length} characters whole: full, before you replace any of it"
        ));
    }

    let mut family = family(&item, &shown.family, linked);
    let (all, most) = (family.len(), limit.unwrap_or(FAMILY));
    family.truncate(most);
    if all > most {
        left_out.push(format!(
            "{} of {all} in the family: limit or full",
            all - most
        ));
    }

    let older = (comments.len()).saturating_sub(given.unwrap_or(0));
    comments.drain(..older);
    let earlier_comments = shown.earlier_comments + older;
    if item.is_uncounted && given.is_none() {
        left_out
            .push("its comments, which bd did not count: limit, or issue_list_comments".to_owned());
    } else if earlier_comments > 0 {
        let given = comments.len();
        let way = if given >= SHOWN_COMMENTS {
            "issue_list_comments".to_owned()
        } else if given + earlier_comments > SHOWN_COMMENTS {
            format!("limit for the latest {SHOWN_COMMENTS}, issue_list_comments for all")
        } else {
            "limit, or issue_list_comments".to_owned()
        };
        left_out.push(format!("{earlier_comments} comments: {way}"));
    }
    let is_long = |comment: &IssueComment| comment.text.chars().count() > COMMENT;
    if comments.iter().any(is_long) {
        left_out.push("the ends of long comments: full".to_owned());
    }
    for comment in &mut comments {
        comment.text = cut_markdown(&comment.text, COMMENT);
    }
    left_out.push("author, dates and the relatives' details: full".to_owned());

    IssueSummary {
        node: shown.node,
        edited: Vec::new(),
        item: ItemSummary {
            reference: item.reference,
            id: item.id,
            title: item.title,
            status: item.status,
            kind: item.kind,
            priority: item.priority,
            url: item.url,
            assignees: item.assignees,
            labels: item.labels,
            updated: item.updated,
            body,
        },
        family,
        comments,
        earlier_comments,
        standing: None,
        shortened: shortened(left_out),
    }
}

/// The item's text, `length` characters: whole when it is short, else each of
/// its parts from the start, with its size where it is cut.
fn body(item: &Item, length: usize) -> String {
    if length <= BODY {
        return item.body.clone();
    }
    let part = |text: &str, most: usize| match text.chars().count() {
        length if length > most => {
            let start = cut_markdown(text, most);
            // A line that closes a code block holds nothing else.
            let gap = if start.ends_with('…') { " " } else { "\n\n" };
            format!("{start}{gap}[{most} of {length} characters]")
        }
        _ => text.to_owned(),
    };
    if item.parts.is_empty() {
        return part(&item.body, DESCRIPTION);
    }
    let parts = item.parts.iter().map(|(name, _)| {
        let text = item.written(*name);
        match name.heading() {
            Some(heading) => format!("## {heading}\n\n{}", part(text, PART)),
            None if *name == TextPart::Description => part(text, DESCRIPTION),
            None => part(text, PART),
        }
    });
    parts.collect::<Vec<_>>().join("\n\n")
}

/// Everyone in the family of `item`, `linked` and its parent first and what is
/// over last, with what `read`, the relatives this node reads, says of each.
fn family(item: &Item, read: &[Item], linked: Option<&str>) -> Vec<Relative> {
    let linked = linked.map(short_reference);
    let named = item.family.relations().into_iter();
    let mut family: Vec<Relative> = named
        .map(|(relation, reference)| {
            let read = read
                .iter()
                .find(|r| r.reference == reference || r.id == reference);
            Relative {
                id: short_reference(reference),
                relation,
                title: read.map(|r| cut(&r.title, TITLE)),
                status: read.map(|r| r.status.clone()),
            }
        })
        .collect();
    family.sort_by_key(|relative| {
        let is_over = matches!(relative.status.as_deref(), Some("closed" | "merged"));
        (
            linked.as_ref() != Some(&relative.id),
            relative.relation != Relation::Parent,
            is_over,
        )
    });
    family
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_issue_contract::Family;

    fn item(id: &str, status: &str) -> Item {
        Item {
            reference: format!("bead:n1:/srv/app#{id}"),
            id: id.into(),
            title: format!("{id} title"),
            status: status.into(),
            ..Item::default()
        }
    }

    #[test]
    fn a_text_cut_in_a_code_block_leaves_the_rest_no_code() {
        let code = |lines| format!("Run:\n\n```sh\n{}```\n\nDone.", "make\n".repeat(lines));
        let (description, notes) = (code(600), code(150));
        let start = description.len() + "\n\n## Notes\n\n".len();
        let item = Item {
            body: format!("{description}\n\n## Notes\n\n{notes}"),
            parts: vec![
                (TextPart::Description, 0..description.len()),
                (TextPart::Notes, start..start + notes.len()),
            ],
            ..item("a-1", "open")
        };
        let short = body(&item, item.body.chars().count());
        for (part, size) in short.split("## Notes").zip(["[1200 of ", "[500 of "]) {
            let (code, after) = part.split_once("…\n```\n\n").expect(part);
            assert!(code.contains("```sh\nmake\n"), "{part}");
            assert!(after.starts_with(size), "{part}");
        }
    }

    #[test]
    fn a_summary_says_the_size_of_what_it_cut_and_what_gives_it() {
        let (long, notes) = ("d".repeat(4_000), "n".repeat(900));
        let reference = |id: &str| format!("bead:n1:/srv/app#{id}");
        let epic = Item {
            body: format!("{long}\n\n## Acceptance criteria\n\nIt works.\n\n## Notes\n\n{notes}"),
            parts: vec![
                (TextPart::Description, 0..4_000),
                (TextPart::Acceptance, 4_026..4_035),
                (TextPart::Notes, 4_047..4_947),
            ],
            family: Family {
                parent: Some(reference("a-0")),
                children: (2..14).map(|n| reference(&format!("a-{n}"))).collect(),
                blockers: vec!["other-9".into()],
                ..Family::default()
            },
            ..item("a-1", "open")
        };
        let mut family = vec![item("a-0", "closed"), item("a-2", "closed")];
        family.extend((3..14).map(|n| item(&format!("a-{n}"), "open")));
        let comment = |n: usize| IssueComment {
            author: "me".into(),
            created: String::new(),
            text: format!("comment {n}"),
        };
        let stands = || IssueStands {
            shown: IssueShown {
                node: "n1".into(),
                item: epic.clone(),
                line: String::new(),
                family: family.clone(),
                comments: (0..5).map(comment).collect(),
                earlier_comments: 3,
            },
            standing: None,
        };
        let short = issue(stands(), None);
        let body = &short.item.body;
        assert!(body.contains("[1200 of 4000 characters]"), "{body}");
        assert!(
            body.contains("## Acceptance criteria\n\nIt works."),
            "{body}"
        );
        assert!(body.contains("[500 of 900 characters]"), "{body}");
        let ids: Vec<&str> = short.family.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids[..3], ["a-0", "other-9", "a-3"], "{ids:?}");
        assert_eq!(ids.len(), FAMILY);
        assert_eq!((short.comments.len(), short.earlier_comments), (0, 8));
        let said = short.shortened.unwrap();
        for part in [
            "4947 characters whole: full",
            "4 of 14 in the family: limit",
            "8 comments: limit",
        ] {
            assert!(said.contains(part), "{part}: {said}");
        }

        // A limit gives no more than the latest 20, so it is not named for the rest.
        let mut many = stands();
        many.shown.comments = (0..SHOWN_COMMENTS).map(comment).collect();
        let said = issue(many, Some(50)).shortened.unwrap();
        assert!(said.contains("3 comments: issue_list_comments"), "{said}");
        let mut many = stands();
        many.shown.earlier_comments = 40;
        let said = issue(many, None).shortened.unwrap();
        assert!(
            said.contains("45 comments: limit for the latest 20"),
            "{said}"
        );

        let more = issue(stands(), Some(50));
        assert_eq!((more.family.len(), more.comments.len()), (14, 5));
        assert_eq!(more.family[13].id, "a-2", "what is closed comes last");
    }
}
