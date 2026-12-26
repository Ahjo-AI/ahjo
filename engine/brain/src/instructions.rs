//! What takes judgement to tend is written in the brain: a folder of
//! instructions, a Markdown file for each, that `brain.toml` names. An agent
//! is told the text; its front matter says what the program lets it do, which
//! the text cannot widen:
//!
//! ```yaml
//! on: [monday, thursday]     # each day when left out
//! given: [inbox, changed]    # the pages it is about: with none now, the agent is not asked
//! may: [edit, append, new, move]
//! folders: [notes, records]  # where a page is before and after its change
//! most: 20                   # pages it may change at a time; else 10
//! ```
//!
//! The agent changes nothing: it proposes, and what is allowed becomes one
//! commit ([`Brain::carry_out`]). So one that fails or is stopped has changed
//! nothing. A page that moves takes the links to it along, also those in
//! other folders and in Records. The instructions are read from the last commit, and no page tool
//! reaches them ([`crate::pages`]).

use std::collections::BTreeSet;
use std::time::Instant;

use ahjo_core::Error;

use crate::commits::{self, Turn, Write};
use crate::folder::Moment;
use crate::front::{self, Fields};
use crate::page::Page;
use crate::policy::{FILE, is_inside};
use crate::tend::{Left, Moved, Tended, Way, goes_on, stays};
use crate::writes::{Plan, one};
use crate::{Brain, Message, WAIT, expiry, sources};

const DAYS: &[&str] = &[
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];
/// What the program's own jobs are called, and what reads the instructions.
const TAKEN: &[&str] = &["expiry", "sources", "instructions"];
const FIELDS: &[&str] = &["on", "given", "may", "folders", "most"];
/// Refusals that may not come again another day.
const FOR_NOW: &[&str] = &[
    PAGE_CHANGED,
    NOT_NOW,
    "page_edited",
    "staged_otherwise",
    "write_stopped",
];
const PAGE_CHANGED: &str = "page_changed";
/// The other changes of the same night are in its way.
const NOT_NOW: &str = "not_now";
/// How many pages one may change when it does not say, and may say.
const MOST: (usize, usize) = (10, 100);
/// How much of what an agent says is told, and goes in a commit.
const SAID: usize = 300;
/// In how many days a page or a part of it may go to the archive at the
/// soonest by an agent's change: the user has had time to see it by then.
const SOONEST: i64 = 30;
/// Pages that coding agents take for their instructions, in lowercase.
const FOR_AGENTS: &[&str] = &[
    "agents.md",
    "agents.override.md",
    "claude.md",
    "claude.local.md",
    "gemini.md",
    "skill.md",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Edit,
    Append,
    New,
    Move,
}

impl Act {
    pub const ALL: &[Act] = &[Act::Edit, Act::Append, Act::New, Act::Move];

    pub fn name(self) -> &'static str {
        match self {
            Act::Edit => "edit",
            Act::Append => "append",
            Act::New => "new",
            Act::Move => "move",
        }
    }

    pub fn named(name: &str) -> Option<Act> {
        (Act::ALL.iter().copied()).find(|act| act.name() == name)
    }
}

/// What an instruction is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Given {
    /// The pages in the inbox, but for those that wait there for a person.
    Inbox,
    /// Those changed since it last ended well, also where it may change
    /// none: what is new in a record belongs on the pages it bears on.
    Changed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Instruction {
    pub name: String,
    pub path: String,
    /// In lowercase; empty for each day.
    pub days: Vec<String>,
    pub given: Vec<Given>,
    pub may: Vec<Act>,
    pub folders: Vec<String>,
    pub most: usize,
    pub text: String,
}

/// The instructions as one commit has them.
#[derive(Debug, Default)]
pub struct Standing {
    pub all: Vec<Instruction>,
    /// Those that cannot be followed.
    pub faulty: Vec<(String, Left)>,
}

/// One change that an agent proposes.
#[derive(Clone, Debug)]
pub struct Proposal {
    pub page: String,
    pub act: Act,
    /// Texts to replace, for an edit.
    pub edits: Vec<(String, String)>,
    /// What to append, or the whole new page.
    pub text: String,
    /// Where to move it.
    pub to: String,
    pub why: String,
}

impl Instruction {
    fn read(name: &str, path: &str, text: &str) -> Result<Instruction, String> {
        if TAKEN.contains(&name) {
            return Err(format!(
                "{name} is the name of a job of the program; name it otherwise"
            ));
        }
        let split = front::split(text);
        let fields = Fields::read(&split);
        if let Some(error) = fields.errors.first() {
            return Err(error.clone());
        }
        if let Some((name, _)) = fields.iter().find(|(name, _)| !FIELDS.contains(name)) {
            return Err(format!("{name}: it has only {}", FIELDS.join(", ")));
        }
        let days: Vec<String> = (fields.many("on").iter())
            .map(|day| day.to_lowercase())
            .collect();
        if let Some(day) = days.iter().find(|day| !DAYS.contains(&day.as_str())) {
            return Err(format!("on: {day} is no day such as monday"));
        }
        let given = (fields.many("given").iter())
            .map(|given| match given.as_str() {
                "inbox" => Ok(Given::Inbox),
                "changed" => Ok(Given::Changed),
                other => Err(format!("given: {other} is neither inbox nor changed")),
            })
            .collect::<Result<_, _>>()?;
        let may: Vec<Act> = (fields.many("may").iter())
            .map(|act| Act::named(act).ok_or_else(|| format!("may: there is no {act}")))
            .collect::<Result<_, _>>()?;
        let folders = fields.many("folders");
        if may.is_empty() || folders.is_empty() {
            return Err("it says in may what it lets the agent do, and in which folders".into());
        }
        let is_wrong = |folder: &&String| {
            folder.is_empty() || folder.starts_with('/') || folder.ends_with('/')
        };
        if let Some(folder) = folders.iter().find(is_wrong) {
            return Err(format!(
                "folders: {folder:?} is no folder from the top of the brain, such as notes/old"
            ));
        }
        let most = match fields.many("most").as_slice() {
            [] => MOST.0,
            [most] => (most.parse().ok())
                .filter(|most| (1..=MOST.1).contains(most))
                .ok_or_else(|| format!("most: it is a number from 1 to {}", MOST.1))?,
            _ => return Err("most: it is one number".into()),
        };
        if split.body.trim().is_empty() {
            return Err("it says nothing to do".into());
        }
        Ok(Instruction {
            name: name.to_owned(),
            path: path.to_owned(),
            days,
            given,
            may,
            folders,
            most,
            text: split.body.trim().to_owned(),
        })
    }

    fn reaches(&self, path: &str) -> bool {
        self.folders.iter().any(|folder| is_inside(path, folder))
    }
}

impl Brain {
    /// The instructions of the last commit, by name.
    pub fn instructions(&self) -> Result<Standing, Error> {
        let mut standing = Standing::default();
        let now = self.folder.now()?;
        let root = &self.folder.root;
        let Some(folder) = &now.policy.tending.instructions else {
            return Ok(standing);
        };
        let Some(commit) = commits::head(root)? else {
            return Ok(standing);
        };
        for path in commits::files_in(root, &commit, folder)? {
            let file = path.rsplit('/').next().unwrap_or(&path);
            let Some(name) = file.strip_suffix(".md") else {
                continue;
            };
            let bytes = commits::file_at(root, &commit, &path)?.unwrap_or_default();
            let read = String::from_utf8(bytes)
                .map_err(|_| "it is not UTF-8 text".to_owned())
                .and_then(|text| Instruction::read(name, &path, &text));
            match read {
                Ok(instruction) => standing.all.push(instruction),
                Err(why) => {
                    // A job of the program keeps its name.
                    let name = if TAKEN.contains(&name) { &path } else { name };
                    (standing.faulty).push((name.to_owned(), Left { path, why }));
                }
            }
        }
        Ok(standing)
    }

    /// The last commit.
    pub fn head(&self) -> Result<Option<String>, Error> {
        commits::head(&self.folder.root)
    }

    /// The commit that following the instruction `name` made after `start`.
    pub fn tended_since(&self, name: &str, start: &str) -> Result<Option<String>, Error> {
        commits::called_since(&self.folder.root, start, &title(name))
    }

    /// The pages that `instruction` is about, at `commit`: those of `unread`
    /// that are still there, then what is new since `since`, the commit it last
    /// ended well at, but for `own`, which it made then. What waits in the
    /// inbox for a person is left in `tended` instead.
    pub fn given(
        &self,
        instruction: &Instruction,
        commit: &str,
        since: Option<(&str, Option<&str>)>,
        unread: &[String],
        tended: &mut Tended,
    ) -> Result<Vec<String>, Error> {
        let now = self.folder.now()?;
        let mut given = BTreeSet::new();
        if let Some(inbox) = &now.policy.inbox
            && instruction.given.contains(&Given::Inbox)
        {
            given.extend(now.pages.inside(inbox).map(|page| page.path.clone()));
        }
        if let Some((since, own)) = since
            && instruction.given.contains(&Given::Changed)
        {
            given.extend(commits::changed_since(
                &self.folder.root,
                since,
                commit,
                own,
            )?);
        }
        given.retain(|path| !unread.contains(path));
        let mut all = unread.to_vec();
        all.extend(given);
        all.retain(|path| {
            let Some(page) = now.pages.at(path) else {
                return false;
            };
            let Some(why) = self.waits(&now, &page.path, &page.kind) else {
                return true;
            };
            // The job that files sources says itself which it holds back.
            if page.kind != now.policy.source_kind() || now.policy.tending.sources.is_none() {
                tended.leave(path, why);
            }
            false
        });
        Ok(all)
    }

    /// Why the page at `path` waits in the inbox for a person, if it does.
    fn waits(&self, now: &Moment, path: &str, kind: &str) -> Option<String> {
        if !now.policy.is_inbox(path) {
            return None;
        }
        if kind == now.policy.source_kind() {
            return Some("the page of a source is filed without an agent, or by a person".into());
        }
        match self.read_now(now, path) {
            Ok((_, _, text)) => sources::holds_secret(&text)
                .then(|| "it seems to hold a password or a key, so no agent is given it".into()),
            Err(error) => Some(error.message),
        }
    }

    /// Makes one commit of what `instruction` allows of `proposals`, whose
    /// writer read the brain from the commit `start` on, and says which it is.
    /// The rest is left, each with its reason.
    pub fn carry_out(
        &self,
        instruction: &Instruction,
        start: &str,
        proposals: &[Proposal],
        way: Way,
        tended: &mut Tended,
    ) -> Result<Option<String>, Error> {
        let root = &self.folder.root;
        let mut turn = Turn::take(root, Instant::now() + WAIT)?;
        let now = self.folder.now()?;
        goes_on(&now, way)?;
        let (mut taken, mut touched) = (Vec::<(Moved, Vec<Write>)>::new(), BTreeSet::new());
        for proposal in proposals {
            let planned = (self.planned(&now, instruction, start, proposal)).and_then(|plan| {
                if taken.len() == instruction.most {
                    let most = instruction.most;
                    let why = format!("it is one more than the {most} it may change");
                    return Err(Error::new(NOT_NOW, why));
                }
                if (plan.writes.iter()).any(|write| touched.contains(&write.path)) {
                    let why = "another of these changes touches the same page";
                    return Err(Error::new(NOT_NOW, why));
                }
                // Alone, so that what cannot be written is told of it.
                turn.plan(root, &plan.writes, false).map(|()| plan)
            });
            match planned {
                Ok(plan) => {
                    touched.extend(plan.writes.iter().map(|write| write.path.clone()));
                    let from = plan.writes.first().map(|write| write.path.clone());
                    let moved = Moved {
                        path: from.unwrap_or_else(|| plan.path.clone()),
                        to: plan.path,
                        parts: None,
                        why: Some(one_line(&proposal.why)),
                        commit: None,
                    };
                    taken.push((moved, plan.writes));
                }
                Err(error) => {
                    if FOR_NOW.contains(&error.code.as_str()) {
                        let page = one(&now, proposal.page.trim());
                        tended.again.push(page.unwrap_or(proposal.page.clone()));
                    }
                    tended.leave_for(&proposal.page, error)?;
                }
            }
        }
        // Those in which the check finds a problem hold up no others.
        loop {
            if taken.is_empty() {
                return Ok(None);
            }
            let writes: Vec<Write> = taken.iter().flat_map(|(_, all)| all.clone()).collect();
            let paths: Vec<String> = writes.iter().map(|write| write.path.clone()).collect();
            turn.plan(root, &writes, false)?;
            let checked = (now.check_copies(root, &turn.copies(), &paths, true))
                .ok_or_else(|| Error::new("git_busy", "the brain's rules are changing"))?;
            let Some(first) = checked.problems.first() else {
                break;
            };
            let of = |writes: &[Write]| {
                (checked.problems.iter())
                    .find(|found| writes.iter().any(|write| found.paths.contains(&write.path)))
            };
            let is_told = taken.iter().any(|(_, writes)| of(writes).is_some());
            if first.paths.iter().any(|path| path == FILE) {
                return Err(Error::new("policy_fault", &first.text));
            }
            taken.retain(|(moved, writes)| {
                // One that is of no page in particular is of all of them.
                let Some(found) = of(writes).or((!is_told).then_some(first)) else {
                    return true;
                };
                tended.leave(&moved.path, format!("the check found: {}", found.text));
                false
            });
        }
        let mut writes = Vec::new();
        let mut done = Vec::new();
        for (moved, its) in taken {
            done.push(moved);
            writes.extend(its);
        }
        let touched = writes.iter().map(|write| write.path.clone()).collect();
        let reasons = (done.iter()).map(|one| {
            let why = one.why.as_deref().unwrap_or_default();
            format!("{}: {why}\n", one.path)
        });
        let text = format!(
            "{}\n\n{}",
            title(&instruction.name),
            reasons.collect::<String>()
        );
        let message = Message {
            text: text.trim_end(),
            is_local: false,
            is_trial: way.is_trial,
            is_blind: false,
        };
        let plan = Plan {
            path: String::new(),
            writes,
            relinked: Vec::new(),
            refused: None,
        };
        let committed = self.apply(turn, message, plan, false)?.committed;
        let commit = committed.commit.clone();
        tended.settle(done, committed, &touched)?;
        Ok(commit)
    }

    /// What `proposal` would write, if it may.
    fn planned(
        &self,
        now: &Moment,
        instruction: &Instruction,
        start: &str,
        proposal: &Proposal,
    ) -> Result<Plan, Error> {
        let (act, name) = (proposal.act, proposal.page.trim());
        if !instruction.may.contains(&act) {
            return Err(stays(format!(
                "{} may not {}",
                instruction.name,
                act.name()
            )));
        }
        let within = |path: &str| match instruction.reaches(path) {
            true => Ok(()),
            false => Err(stays(format!("{} does not reach {path}", instruction.name))),
        };
        if act == Act::New {
            let path = self.place(now, name)?;
            within(&path)?;
            is_plain(&path)?;
            is_for_people(&path)?;
            let new = Page::read(&path, &proposal.text, &now.policy);
            if new.is_archived || new.is_record(&now.policy) || new.stored.is_some() {
                return Err(stays("a new page is no Record, source or archived page"));
            }
            if sources::holds_secret(&proposal.text) {
                return Err(stays("it would hold what seems to be a password or a key"));
            }
            expires_late(("", None), (&proposal.text, &new))?;
            return self.plan_new(path, proposal.text.trim_end().to_owned() + "\n");
        }
        let path = one(now, name)?;
        within(&path)?;
        is_for_people(&path)?;
        let (page, old, text) = self.read_now(now, &path)?;
        if page.is_archived {
            return Err(stays("it is in the archive, which stays as it is"));
        }
        if commits::file_at(&self.folder.root, start, &path)?.as_ref() != Some(&old) {
            return Err(Error::new(
                PAGE_CHANGED,
                "it changed after the agent began, or has work that is not committed",
            ));
        }
        if act == Act::Move {
            let to = self.place(now, proposal.to.trim())?;
            within(&to)?;
            is_plain(&to)?;
            is_for_people(&to)?;
            let new = Page::read(&to, &text, &now.policy);
            if new.is_archived {
                return Err(stays("only what expired goes to the archive"));
            }
            if page.is_record(&now.policy) && !new.is_record(&now.policy) {
                return Err(stays("it is a Record, and would be none there"));
            }
            let base = crate::writes::version(&old);
            let mut plan = self.plan_move(now, &path, &to, Some(&base))?;
            return match plan.refused.take() {
                Some(refused) => Err(refused),
                None => Ok(plan),
            };
        }
        if page.is_record(&now.policy) {
            return Err(stays("a Record stays as it was received; it may only move"));
        }
        let mut plan = match act {
            Act::Append => {
                let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
                let more = proposal.text.trim().lines().collect::<Vec<_>>().join(end);
                if more.is_empty() {
                    return Err(stays("there is nothing to append"));
                }
                let new = format!("{}{end}{end}{more}{end}", text.trim_end());
                Plan::of(path.clone(), Some(old), new)
            }
            _ => self.plan_edit(now, &path, &proposal.edits)?,
        };
        if let Some(refused) = plan.refused.take() {
            return Err(refused);
        }
        let new = plan.writes[0].new.clone().unwrap_or_default();
        let new_text = String::from_utf8_lossy(&new);
        if new_text == text {
            return Err(stays("the change changes nothing"));
        }
        let new = Page::read(&path, &new_text, &now.policy);
        let said = |page: &Page| {
            let front = [&page.kind, &page.origin, &page.entity].map(String::clone);
            (front, page.stored.clone(), page.expired_from.clone())
        };
        if said(&page) != said(&new) {
            return Err(stays(
                "it would change what kind of page it is, or its origin",
            ));
        }
        if !page.aliases.iter().all(|name| new.aliases.contains(name)) {
            return Err(stays("it would take a name from the page"));
        }
        if sources::holds_secret(&new_text) && !sources::holds_secret(&text) {
            return Err(stays("it would hold what seems to be a password or a key"));
        }
        expires_late((&text, Some(&page)), (&new_text, &new))?;
        Ok(plan)
    }
}

/// Refuses the text and page `new` when it lets go to the archive too soon
/// what `old` did not, be it by a new day or by where a day stands.
fn expires_late(old: (&str, Option<&Page>), new: (&str, &Page)) -> Result<(), Error> {
    let today = expiry::today();
    let day = |days: i64| expiry::day_of(&format!("{days}d"), &today).unwrap_or_default();
    let soonest = day(SOONEST);
    let is_soon = |page: &Page| page.expires.as_ref().is_some_and(|day| *day < soonest);
    let was = old.1.and_then(|page| page.expires.as_ref());
    let mut is_early = is_soon(new.1) && was != new.1.expires.as_ref();
    // The lines of a text that hold on a day, and those that are gone by it.
    let lines = |parts: Vec<String>| -> Vec<String> {
        let all = parts.iter().flat_map(|part| part.lines()).map(str::trim);
        all.filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let split = |text: &str, day: &str| {
        let body = front::split(text).body;
        let goes = expiry::cut(body, &expiry::past(body, day)).1;
        (lines(expiry::holding(body, day)), lines(goes))
    };
    // What goes anyway may be corrected; on no day may more go, nor other text.
    let takes_more = |day: &str| {
        let ((held, went), (_, goes)) = (split(old.0, day), split(new.0, day));
        let is_taken = |line: &String| held.contains(line) && !went.contains(line);
        goes.len() > went.len() || goes.iter().any(is_taken)
    };
    is_early |= takes_more(&today) || (1..=SOONEST).any(|days| takes_more(&day(days)));
    match is_early {
        true => Err(stays(format!(
            "an agent lets nothing expire sooner than in {SOONEST} days"
        ))),
        false => Ok(()),
    }
}

/// Refuses a path that an agent gives when it could be more than a name where
/// it is written, as in the links of every page that names it.
fn is_plain(path: &str) -> Result<(), Error> {
    let is_fine = |letter: char| letter.is_alphanumeric() || "/-_.".contains(letter);
    if !path.chars().all(is_fine) {
        return Err(stays(
            "a path that an agent gives has only letters, digits, - and _",
        ));
    }
    Ok(())
}

/// Refuses a page that coding agents take for their instructions.
fn is_for_people(path: &str) -> Result<(), Error> {
    let file = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    match FOR_AGENTS.contains(&file.as_str()) {
        true => Err(stays(format!(
            "coding agents would follow a page called {file}"
        ))),
        false => Ok(()),
    }
}

/// The first line of the commit that following the instruction `name` makes.
fn title(name: &str) -> String {
    format!("Tend: {name}")
}

/// What an agent `said` as one short line that is only text, for a commit's
/// message and a terminal.
pub fn one_line(said: &str) -> String {
    let is_space = |letter: char| letter.is_whitespace() || letter.is_control();
    // They have no width, or turn the text after them around.
    let is_hidden = |letter: &char| {
        matches!(letter, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}' | '\u{feff}')
    };
    let said: String = said.chars().filter(|letter| !is_hidden(letter)).collect();
    let words: Vec<&str> = said
        .split(is_space)
        .filter(|word| !word.is_empty())
        .collect();
    words.join(" ").chars().take(SAID).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_instruction_says_what_it_lets_the_agent_do() {
        let read = |front: &str| {
            Instruction::read(
                "file",
                "tending/file.md",
                &format!("---\n{front}\n---\nDo.\n"),
            )
        };
        let good = read("on: Monday\ngiven: [inbox]\nmay: [move, edit]\nfolders: notes").unwrap();
        assert_eq!(good.days, ["monday"]);
        assert_eq!(good.may, [Act::Move, Act::Edit]);
        assert_eq!((good.most, good.text.as_str()), (10, "Do."));
        for (front, why) in [
            ("may: edit", "in which folders"),
            ("folders: notes", "in may"),
            ("may: delete\nfolders: notes", "there is no delete"),
            ("may: edit\nfolders: /notes", "is no folder"),
            ("may: edit\nfolders: notes\nmost: 0", "from 1 to"),
            ("may: edit\nfolders: notes\non: noon", "no day"),
            ("may: edit\nfolders: notes\ngiven: all", "neither"),
            ("may: edit\nfolders: notes\nmodel: big", "it has only"),
        ] {
            let said = read(front).unwrap_err();
            assert!(said.contains(why), "{front}: {said}");
        }
        let nothing = Instruction::read("a", "a.md", "---\nmay: edit\nfolders: a\n---\n");
        assert_eq!(nothing.unwrap_err(), "it says nothing to do");
    }

    #[test]
    fn what_an_agent_says_is_one_short_line() {
        assert_eq!(
            one_line("It\n  reads\u{1b}[2J\u{202e} well\u{200b}."),
            "It reads [2J well."
        );
        assert_eq!(one_line(&"a".repeat(1000)).len(), SAID);
    }
}
