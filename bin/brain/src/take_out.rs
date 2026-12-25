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
use ahjo_brain_server::taking_out::{Found, Noted, Original, Step, TakingOut, Why, at};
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

    let mut asked = name.clone();
    // What an earlier run left to do, should the user say no now.
    let mut left = None;
    let noted = match work.noted()? {
        Some(noted) if !is_of(&noted.original, &name) => {
            let first = &noted.original.name;
            return Err(Failed::said(format!(
                "taking out {first} is not finished; run brain take-out {first} first"
            )));
        }
        Some(noted) => match again(&work, &noted).map_err(|failed| unfinished(&work, failed))? {
            Again::GoOn => {
                say(&format!(
                    "Going on with {}, which an earlier run did not finish.",
                    noted.original.name
                ))?;
                Some(noted)
            }
            Again::Ask { page, is_whole } => {
                match is_whole {
                    true => work.forget()?,
                    false => left = Some(noted),
                }
                asked = page;
                None
            }
        },
        None => None,
    };
    let noted = match noted {
        Some(noted) => noted,
        None => match ask(&work, &asked, left)? {
            Some(noted) => noted,
            None => return Ok(ExitCode::from(crate::NOT_SO)),
        },
    };
    finish(&brain, &work, noted)
        .await
        .map_err(|failed| unfinished(&work, failed))
}

enum Again {
    GoOn,
    /// Its page is not as the user was asked about it.
    Ask {
        page: String,
        /// Whether nothing of it could be deleted as the pages stand.
        is_whole: bool,
    },
}

/// How to go on with what an earlier run left.
fn again(work: &TakingOut, noted: &Noted) -> Result<Again, Failed> {
    if noted.sources != work.sources() {
        return Err(Failed::said(format!(
            "this was begun with the folder of originals {}, and the settings name {} now",
            noted.sources.display(),
            work.sources().display()
        )));
    }
    let Some(page) = (noted.original.page.as_ref()).filter(|_| noted.step == Step::Page) else {
        return Ok(Again::GoOn);
    };
    match work.is_unchanged(page)? {
        Some(true) => Ok(Again::GoOn),
        Some(false) => {
            say("Its page has changed since an earlier run that deleted nothing.")?;
            Ok(Again::Ask {
                page: page.path.clone(),
                is_whole: true,
            })
        }
        None => match work.moved(noted)? {
            None => Ok(Again::GoOn),
            Some((page, is_whole)) => {
                say(&format!("Its page is now at {page}."))?;
                Ok(Again::Ask { page, is_whole })
            }
        },
    }
}

/// Shows what would go, and notes it once the user has typed its name. None
/// when they did not. `left` is what an earlier run began of the same.
fn ask(work: &TakingOut, name: &str, left: Option<Noted>) -> Result<Option<Noted>, Failed> {
    let unchanged = |failed: Failed| match &left {
        Some(_) => unfinished(work, failed),
        None => Failed {
            message: format!("{}\nNothing was changed.", failed.message),
            ..failed
        },
    };
    let found = (work.find(name)).map_err(|error| unchanged(error.into()))?;
    if !found.linked_from.is_empty() {
        return Err(unchanged(Failed::said(format!(
            "these pages link to {}. Take the links out of them, then run this again:\n{}",
            found.original.name,
            listed(&found.linked_from)
        ))));
    }
    say(&before(&found, work.has_backup()))?;
    if !is_agreed(&found.original.name)? {
        say("Nothing was changed.")?;
        if let Some(left) = &left {
            say(&not_finished(left))?;
        }
        return Ok(None);
    }
    let mut original = found.original;
    let mut known: Vec<String> = found.stay.into_values().flatten().collect();
    let mut gone = Vec::new();
    let is_begun = left.is_some();
    if let Some(left) = left {
        for hash in left.original.hashes {
            if !original.hashes.contains(&hash) {
                original.hashes.push(hash);
            }
        }
        known.extend(left.known);
        gone = left.gone;
    }
    let noted = Noted {
        step: match original.page {
            Some(_) => Step::Page,
            None => Step::Files,
        },
        original,
        sources: work.sources().to_owned(),
        known,
        gone,
        is_begun,
    };
    work.note(&noted)?;
    at("noted");
    Ok(Some(noted))
}

fn not_finished(noted: &Noted) -> String {
    let name = &noted.original.name;
    format!(
        "{}. This is not finished. Run brain take-out {name} again to finish it; brain status \
         says so until then.",
        noted.so_far()
    )
}

/// What went wrong, with what is done and left, if anything is.
fn unfinished(work: &TakingOut, failed: Failed) -> Failed {
    let end = match work.noted() {
        Ok(None) => return failed,
        Ok(Some(noted)) => not_finished(&noted),
        Err(_) => "This is not finished.".to_owned(),
    };
    Failed {
        message: format!("{}\n{end}", failed.message),
        ..failed
    }
}

/// Does what is left, from the step that is noted.
async fn finish(brain: &Instance, work: &TakingOut, mut noted: Noted) -> Result<ExitCode, Failed> {
    if noted.step == Step::Page {
        delete_page(brain, work, &noted).await?;
        at("page");
        noted.step = Step::Files;
        work.note(&noted)?;
    }

    // Done again by a run that goes on from later: the same bytes may have
    // been put in once more.
    let stay = work.delete_files(&noted.original.hashes)?;
    for (hash, pages) in &stay {
        let what = match noted.gone.contains(hash) {
            true => format!(
                "The file {}… was deleted and has been put in again. It stays, as these pages \
                 name it:",
                short(hash)
            ),
            false => format!("The file {}… stays, as these pages name it:", short(hash)),
        };
        say(&format!("{what}\n{}", listed(pages)))?;
    }
    let deleted: Vec<String> = (noted.original.hashes.iter())
        .filter(|hash| !stay.contains_key(*hash))
        .cloned()
        .collect();
    if !deleted.is_empty() {
        say(match stay.is_empty() {
            true => "Its files are deleted.",
            false => "Its other files are deleted.",
        })?;
    }
    at("files");
    let was_gone = std::mem::take(&mut noted.gone);
    noted.gone = (noted.original.hashes.iter())
        .filter(|hash| was_gone.contains(hash) || deleted.contains(hash))
        .cloned()
        .collect();
    noted.step = Step::Index;
    work.note(&noted)?;

    work.empty_index(&noted.original, &stay)?;
    say(match stay.is_empty() {
        true => "The search index holds nothing of it.",
        false => "The search index holds nothing of it but through the pages named above.",
    })?;
    at("index");
    noted.step = Step::Backup;
    work.note(&noted)?;

    match (work.has_backup(), noted.gone.is_empty()) {
        (false, _) => say(NO_BACKUP)?,
        (true, true) => say("The backup was not touched, as its files stay.")?,
        (true, false) => {
            let is_back = noted.gone.iter().any(|hash| stay.contains_key(hash));
            work.empty_backup(&noted.gone).map_err(|error| {
                let mut failed = Failed::from(error);
                if is_back {
                    failed.message.push_str(
                        "\nIf it refuses because the file has been put in again, delete the page \
                         that names it with brain delete, then run this again.",
                    );
                }
                failed
            })?;
        }
    }
    at("backup");

    let remains = work.remains(&noted.original, &stay)?;
    if !remains.is_empty() {
        noted.step = Step::Files;
        work.note(&noted)?;
        return Err(Failed::said(format!(
            "at the end, this still holds it:\n{}",
            listed(&remains)
        )));
    }
    work.forget()?;
    say(&after(&noted.original, stay.is_empty(), work.has_backup()))?;
    Ok(ExitCode::SUCCESS)
}

/// Has the server delete the page, unless that is done.
async fn delete_page(brain: &Instance, work: &TakingOut, noted: &Noted) -> Result<(), Failed> {
    let Some(page) = &noted.original.page else {
        return Ok(());
    };
    if work.is_unchanged(page)?.is_none() {
        // Moved while the user was asked.
        if let Some((path, _)) = work.moved(noted)? {
            return Err(Failed::said(format!("its page is now at {path}")));
        }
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
        if work.is_unchanged(page)?.is_some() && !noted.is_begun {
            work.forget()?;
            return Err(Failed::said(format!(
                "its page was not deleted, and nothing was changed: {why}"
            )));
        }
        return Err(Failed::said(why));
    }
    let done = answer?;
    say("Its page is deleted.")?;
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
            "These pages may quote it or name it by its hash, and are not changed:\n{}",
            listed(&original.quoted)
        ));
    }
    for (hash, why) in &original.uncompared {
        let why = match why {
            Why::Missing => "is not there any more",
            Why::NoText => "has no text here to compare",
            Why::Short => "has too few words to compare",
            Why::Large => "is too large to compare",
        };
        lines.push(format!(
            "The file {}… {why}, so pages that quote it could not be looked for.",
            short(hash)
        ));
    }
    lines
}

/// What the user is told at the end: no program can take these out.
fn after(original: &Original, is_all: bool, has_backup: bool) -> String {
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
    if !has_backup {
        lines.push(
            "  any backup of the brain's originals, as the settings name no program that takes \
             files out of one"
                .to_owned(),
        );
    }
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
