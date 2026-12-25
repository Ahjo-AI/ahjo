//! `brain take-out`: the user's own command that takes an original out of the
//! brain for good (AH257). It asks a person, so it needs a terminal, and the
//! server has no request that starts it: the page goes by the request that
//! deletes any page, and the rest is done here, beside the server.
//!
//! The order is the page, the files, the search index, the backup. What comes
//! next is written down before it begins, so one that is cut off is finished
//! by the next run.

use std::io::{IsTerminal, Write};
use std::process::ExitCode;

use ahjo_brain_contract::pages::PageDelete;
use ahjo_brain_server::taking_out::{Found, Named, Noted, Original, Step, TakingOut, at};
use ahjo_node_kit::product::{Args, Instance};

use crate::write::is_local;
use crate::{Failed, meant};

const USAGE: &str = "usage: brain take-out PAGE|HASH, which has no flags";

pub async fn run(words: &[String]) -> Result<ExitCode, Failed> {
    let args = Args::read(words, &[], 1..=usize::MAX, USAGE)?;
    let name = args.named().join(" ");
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        return Err(Failed::usage(
            "take-out deletes for good, so it asks a person: run it yourself in a terminal",
        ));
    }
    let brain = meant(None)?;
    let here = brain.here()?;
    let work = TakingOut::begin(&brain.config, &here.data)?;
    // The server deletes the page, and lets the search index go of it.
    brain.answers().await?;

    let mut noted = match work.noted()? {
        Some(noted) if !is_of(&noted.original, &name) => {
            let first = &noted.original.name;
            return Err(Failed::said(format!(
                "taking out {first} is not finished; run brain take-out {first} first"
            )));
        }
        // Its page was changed before anything was deleted.
        Some(noted) if noted.step == Step::Page && is_changed(&work, &noted.original)? => {
            work.forget()?;
            say("Its page has changed since an earlier run that deleted nothing.")?;
            None
        }
        noted => noted,
    };
    if let Some(noted) = &noted {
        say(&format!(
            "Going on with {}, which an earlier run did not finish.",
            noted.original.name
        ))?;
    }
    if noted.is_none() {
        let found = work.find(&name)?;
        if !found.linked_from.is_empty() {
            return Err(Failed::said(format!(
                "these pages link to {}; nothing was changed. Take the links out of them, then \
                 run this again:\n{}",
                found.original.name,
                listed(&found.linked_from)
            )));
        }
        say(&before(&found, work.has_backup()))?;
        if !is_agreed(&found.original.name)? {
            say("Nothing was changed.")?;
            return Ok(ExitCode::from(crate::NOT_SO));
        }
        let new = Noted {
            step: match found.original.page {
                Some(_) => Step::Page,
                None => Step::Files,
            },
            original: found.original,
        };
        work.note(&new)?;
        at("noted");
        noted = Some(new);
    }
    let Some(noted) = noted else {
        return Ok(ExitCode::SUCCESS);
    };
    let name = noted.original.name.clone();
    finish(&brain, &work, noted).await.map_err(|failed| {
        let is_over = matches!(work.noted(), Ok(None));
        match is_over {
            true => failed,
            false => Failed {
                message: format!(
                    "{}\nThis is not finished. Run brain take-out {name} again to finish it; \
                     brain status says so until then.",
                    failed.message
                ),
                ..failed
            },
        }
    })
}

/// Does what is left, from the step that is noted.
async fn finish(brain: &Instance, work: &TakingOut, mut noted: Noted) -> Result<ExitCode, Failed> {
    if noted.step == Step::Page {
        if let Some(page) = &noted.original.page {
            delete_page(brain, work, page).await?;
        }
        at("page");
        noted.step = Step::Files;
        work.note(&noted)?;
    }

    // Done again by a run that goes on from later: the same bytes may have
    // been put in once more.
    let original = &noted.original;
    let stay = work.delete_files(&original.hashes)?;
    let gone: Vec<String> = (original.hashes.iter())
        .filter(|hash| !stay.contains_key(*hash))
        .cloned()
        .collect();
    for (hash, pages) in &stay {
        say(&format!(
            "The file {} stays, as these pages name it:\n{}",
            short(hash),
            listed(pages)
        ))?;
    }
    if !gone.is_empty() {
        say("Its files are deleted.")?;
    }
    at("files");
    noted.step = Step::Index;
    work.note(&noted)?;

    work.empty_index(noted.original.page.as_ref())?;
    say("The search index holds nothing of it.")?;
    at("index");
    noted.step = Step::Backup;
    work.note(&noted)?;

    match (work.has_backup(), gone.is_empty()) {
        (false, _) => say(NO_BACKUP)?,
        (true, true) => say("The backup was not touched, as its files stay.")?,
        (true, false) => work.empty_backup(&gone)?,
    }
    at("backup");
    work.forget()?;
    say(&after(&noted.original, stay.is_empty()))?;
    Ok(ExitCode::SUCCESS)
}

/// Has the server delete the page, unless that is done.
async fn delete_page(brain: &Instance, work: &TakingOut, page: &Named) -> Result<(), Failed> {
    if work.is_unchanged(page)?.is_none() {
        return say("Its page is deleted.");
    }
    let request = PageDelete {
        page: page.path.clone(),
        message: format!(
            "Delete {}: the user takes its original out for good",
            page.path
        ),
        base: Some(page.version.clone()),
        local: is_local(),
    };
    let answer = brain.call(&request).await;
    let refused = match &answer {
        // Its answer did not come, and it may still do it.
        Err(error) if ["timeout", "internal"].contains(&error.code.as_str()) => None,
        Err(error) => Some(error.message.clone()),
        Ok(done) if !done.problems.is_empty() => Some(
            (done.problems.iter().map(|problem| problem.text.as_str()))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        Ok(_) => None,
    };
    if let Some(why) = refused {
        // Refused, so the page and all else is as it was.
        if work.is_unchanged(page)?.is_some() {
            work.forget()?;
            return Err(Failed::said(format!(
                "its page was not deleted, and nothing was changed: {why}"
            )));
        }
        return Err(Failed::said(why));
    }
    let done = answer?;
    let commit = done.commit.as_deref().map_or_else(String::new, |commit| {
        format!(", in commit {}", &commit[..commit.len().min(10)])
    });
    say(&format!("Its page is deleted{commit}."))?;
    match &done.unpushed {
        Some(unpushed) => say(&unpushed.text),
        None => Ok(()),
    }
}

const NO_BACKUP: &str = "No backup was touched: this brain's settings name no program that takes \
                         files out of one ([brain.backup] take_out).";

fn is_of(original: &Original, name: &str) -> bool {
    let name = name.trim();
    let is_page = (original.page.iter()).any(|page| page.path == name);
    let hash = name.to_lowercase();
    name == original.name || is_page || original.hashes.contains(&hash)
}

/// Whether its page is there and reads otherwise than when it was found.
fn is_changed(work: &TakingOut, original: &Original) -> Result<bool, Failed> {
    Ok(match &original.page {
        Some(page) => work.is_unchanged(page)? == Some(false),
        None => false,
    })
}

/// What the user is told before anything is changed.
fn before(found: &Found, has_backup: bool) -> String {
    let original = &found.original;
    let mut lines = vec!["This takes out for good, with no way back:".to_owned()];
    if let Some(page) = &original.page {
        lines.push(format!("  the page {}", page.path));
    }
    let (mut going, mut staying) = (Vec::new(), Vec::new());
    for hash in &original.hashes {
        let mut files: Vec<String> = (found.files.iter())
            .filter(|(name, _)| name.starts_with(hash.as_str()))
            .map(|(name, bytes)| {
                let kind = &name[hash.len()..];
                format!("{}…{kind}, {}", short(hash), size(*bytes))
            })
            .collect();
        if files.is_empty() {
            files.push(format!("{}…, which is not there any more", short(hash)));
        }
        match found.stay.get(hash) {
            None => going.extend(files),
            Some(pages) => staying.push((files.join(" and "), pages)),
        }
    }
    lines.extend(going.iter().map(|file| format!("  the file {file}")));
    if !going.is_empty() {
        lines.push(match has_backup {
            true => "  what the backup holds of these files, its history included".to_owned(),
            false => NO_BACKUP.to_owned(),
        });
    }
    for (file, pages) in staying {
        lines.push(format!(
            "The file {file} stays, as these pages name it too:\n{}",
            listed(pages)
        ));
    }
    lines.extend(quoted(original));
    lines.join("\n")
}

/// What other pages have of it, which stays.
fn quoted(original: &Original) -> Vec<String> {
    let mut lines = Vec::new();
    if !original.quoted.is_empty() {
        lines.push(format!(
            "These pages have words of it or name it by its hash, and are not changed:\n{}",
            listed(&original.quoted)
        ));
    }
    if !original.is_compared {
        lines.push(
            "It has no text here to compare, so pages that quote it could not be looked for."
                .to_owned(),
        );
    }
    lines
}

/// What the user is told at the end: no program can take these out.
fn after(original: &Original, is_all: bool) -> String {
    let what = match is_all {
        true => "Taken out",
        false => "Taken out, but for the files that stay",
    };
    let mut lines = vec![format!("{what}: {}.", original.name)];
    lines.push("What remains elsewhere:".to_owned());
    if original.page.is_some() {
        lines.push(
            "  its page as it was, with its name, its size and any excerpt, in the history of the \
             brain's pages in Git, also where that is pushed to"
                .to_owned(),
        );
    }
    lines.push("  what agents wrote from it on other pages, and those pages' history".to_owned());
    lines.push("  what a model or a chat has read of it".to_owned());
    if !original.origin.is_empty() {
        lines.push(format!(
            "  what is where it came from, which is not touched: {}",
            original.origin
        ));
    }
    lines.extend(quoted(original));
    lines.join("\n")
}

/// Whether the user types the name.
fn is_agreed(name: &str) -> Result<bool, Failed> {
    print!("To take it out, type {name}: ");
    std::io::stdout().flush().map_err(Failed::said)?;
    let mut typed = String::new();
    (std::io::stdin().read_line(&mut typed)).map_err(Failed::said)?;
    Ok(typed.trim() == name)
}

fn say(words: &str) -> Result<(), Failed> {
    writeln!(std::io::stdout(), "{words}").map_err(Failed::said)
}

fn listed(pages: &[String]) -> String {
    (pages.iter().map(|page| format!("  {page}")))
        .collect::<Vec<_>>()
        .join("\n")
}

fn short(hash: &str) -> &str {
    &hash[..hash.len().min(12)]
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} bytes"),
        1024..1_048_576 => format!("{} KB", bytes / 1024),
        _ => format!("{} MB", bytes / 1_048_576),
    }
}
