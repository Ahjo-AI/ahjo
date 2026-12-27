//! The commands that change the brain, and those that look back at what was
//! changed.

use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

use ahjo_brain_contract::pages::{
    KeptClear, KeptList, NewFields, PageCommit, PageDelete, PageEdit, PageHistory, PageMove,
    PageNew, PagePull, PageVersionShow, PageWrite, PageWritten, Settling, SignJudge, SignList,
    SourceAdd, StatusShow, TendingJob, TendingRun, TendingShow, TextEdit, WriteSettle,
};
use ahjo_core::TypedCommand;
use ahjo_node_kit::from::Session;
use ahjo_node_kit::product::{Args, Instance};
use serde::Serialize;
use serde_json::json;

use crate::{COMMON, Failed, NOT_SO, meant, print, show, used};

/// Reads `words` with `-m` as Git has it.
fn read(
    words: &[String],
    flags: &[&'static str],
    count: std::ops::RangeInclusive<usize>,
    missing: &str,
) -> Result<Args, Failed> {
    let words: Vec<String> = (words.iter())
        .map(|word| match word.as_str() {
            "-m" => "--message".to_owned(),
            _ => word.clone(),
        })
        .collect();
    Ok(Args::read(&words, &[flags, COMMON], count, missing)?)
}

/// Whether whoever runs this keeps its commits off the remote for now.
pub fn is_local() -> bool {
    std::env::var("BRAIN_NO_SYNC").is_ok_and(|set| set == "1")
}

fn message(args: &Args, usage: &str) -> Result<String, Failed> {
    (args.value("--message"))
        .map(str::to_owned)
        .ok_or_else(|| Failed::usage(usage))
}

/// What became of a change: in words, or whole for who asked for JSON.
fn done(
    args: &Args,
    answer: &impl Serialize,
    problems: Vec<&str>,
    refused: &str,
    words: String,
) -> Result<ExitCode, Failed> {
    if !problems.is_empty() && !args.has("--json") {
        let problems = problems.join("\n");
        return Err(Failed::said(format!(
            "brain check refuses this {refused}:\n{problems}"
        )));
    }
    print(args, answer, words)?;
    Ok(match problems.is_empty() {
        true => ExitCode::SUCCESS,
        false => ExitCode::from(NOT_SO),
    })
}

/// Has the server make a change, whose commit then names the agent that this
/// command ran for, where it ran for one.
async fn change<C: TypedCommand>(brain: &Instance, request: &C) -> Result<C::Output, Failed> {
    let from = Session::here().await;
    Ok(brain.call_from(request, from.as_ref()).await?)
}

/// Whichever command made it, a commit is told of as one.
fn committed(brain: &Instance, commit: Option<&str>, files: &[String]) {
    if commit.is_some() {
        used::tell(brain, json!({"cmd": "commit", "files": files.len()}));
    }
}

fn written(
    brain: &Instance,
    args: &Args,
    answer: &PageWritten,
    what: &str,
) -> Result<ExitCode, Failed> {
    committed(brain, answer.commit.as_deref(), &answer.files);
    let problems = answer.problems.iter().map(|problem| problem.text.as_str());
    let refused = "change; nothing was changed";
    done(
        args,
        answer,
        problems.collect(),
        refused,
        show::written(answer, what),
    )
}

pub async fn commit(words: &[String]) -> Result<ExitCode, Failed> {
    let args = read(words, &["--message=", "--all"], 0..=usize::MAX, "")?;
    let request = PageCommit {
        message: message(&args, "brain commit -m <message> <paths>")?,
        paths: args.named().to_vec(),
        all: args.has("--all"),
        local: is_local(),
    };
    let brain = meant(None)?;
    let answer = change(&brain, &request).await?;
    committed(&brain, answer.commit.as_deref(), &answer.files);
    let problems = answer.problems.iter().map(|problem| problem.text.as_str());
    let refused = "commit; fix and commit again (nothing was committed)";
    done(
        &args,
        &answer,
        problems.collect(),
        refused,
        show::committed(&answer),
    )
}

pub async fn page(words: &[String]) -> Result<ExitCode, Failed> {
    const USAGE: &str =
        "brain write <path> -m <message> --new|--base <version>|--replace|--new --replace";
    let flags = &["--message=", "--base=", "--new", "--replace", "--file="];
    let args = read(words, flags, 1..=1, USAGE)?;
    let message = message(&args, USAGE)?;
    let text = match args.value("--file") {
        Some(file) => std::fs::read_to_string(file)
            .map_err(|error| Failed::said(format!("{file}: {error}")))?,
        None => {
            let mut text = String::new();
            (std::io::stdin().read_to_string(&mut text))
                .map_err(|error| Failed::said(format!("input: {error}")))?;
            text
        }
    };
    let request = PageWrite {
        path: args.named()[0].clone(),
        text,
        message,
        base: args.value("--base").map(str::to_owned),
        new: args.has("--new"),
        replace: args.has("--replace"),
        local: is_local(),
    };
    let brain = meant(None)?;
    let answer = change(&brain, &request).await?;
    written(&brain, &args, &answer, "wrote")
}

pub async fn edit(words: &[String]) -> Result<ExitCode, Failed> {
    const USAGE: &str = "brain edit <page> -m <message> --old <text> --new <text>";
    let flags = &["--message=", "--old=", "--new="];
    let args = read(words, flags, 1..=usize::MAX, USAGE)?;
    let message = message(&args, USAGE)?;
    let (old, new): (Vec<&str>, Vec<&str>) = (
        args.values("--old").collect(),
        args.values("--new").collect(),
    );
    if old.is_empty() || old.len() != new.len() {
        return Err(Failed::usage(format!("give each --old its --new: {USAGE}")));
    }
    let request = PageEdit {
        page: args.named().join(" "),
        edits: (old.iter().zip(&new))
            .map(|(old, new)| TextEdit {
                old_text: (*old).to_owned(),
                new_text: (*new).to_owned(),
            })
            .collect(),
        message,
        local: is_local(),
    };
    let brain = meant(None)?;
    let answer = change(&brain, &request).await?;
    written(&brain, &args, &answer, "edited")
}

pub async fn delete(words: &[String]) -> Result<ExitCode, Failed> {
    const USAGE: &str = "brain delete <page> -m <message> --base <version>";
    let args = read(words, &["--message=", "--base="], 1..=usize::MAX, USAGE)?;
    let request = PageDelete {
        page: args.named().join(" "),
        message: message(&args, USAGE)?,
        base: args.value("--base").map(str::to_owned),
        local: is_local(),
    };
    let brain = meant(None)?;
    let answer = change(&brain, &request).await?;
    written(&brain, &args, &answer, "deleted")
}

pub async fn move_page(words: &[String]) -> Result<ExitCode, Failed> {
    const USAGE: &str = "brain move <page> <path> -m <message> --base <version>";
    let args = read(words, &["--message=", "--base="], 2..=2, USAGE)?;
    let request = PageMove {
        page: args.named()[0].clone(),
        to: args.named()[1].clone(),
        message: message(&args, USAGE)?,
        base: args.value("--base").map(str::to_owned),
        local: is_local(),
    };
    let brain = meant(None)?;
    let answer = change(&brain, &request).await?;
    written(&brain, &args, &answer, "moved to")
}

/// What a new page can say of itself.
const ABOUT: &[&str] = &[
    "--summary=",
    "--facets=",
    "--aliases=",
    "--origin=",
    "--expires=",
];

fn about(args: &Args) -> NewFields {
    let one = |flag: &str| args.value(flag).map(str::to_owned);
    let many = |flag: &str| -> Vec<String> {
        (args.values(flag).flat_map(|list| list.split(',')))
            .map(|item| item.trim().to_owned())
            .filter(|item| !item.is_empty())
            .collect()
    };
    NewFields {
        summary: one("--summary"),
        facets: many("--facets"),
        aliases: many("--aliases"),
        origin: one("--origin"),
        expires: one("--expires"),
    }
}

pub async fn new(words: &[String]) -> Result<ExitCode, Failed> {
    const USAGE: &str = "brain new <kind> <subject> <title>";
    let args = read(words, ABOUT, 3..=usize::MAX, USAGE)?;
    let request = PageNew {
        kind: args.named()[0].clone(),
        subject: args.named()[1].clone(),
        title: args.named()[2..].join(" "),
        about: about(&args),
    };
    let brain = meant(None)?;
    let made = brain.call(&request).await?;
    let (kind, subject) = (&request.kind, &request.subject);
    used::tell(
        &brain,
        json!({"cmd": "new", "kind": kind, "subject": subject}),
    );
    print(&args, &made, made.file.clone())?;
    Ok(ExitCode::SUCCESS)
}

pub async fn add_source(words: &[String]) -> Result<ExitCode, Failed> {
    const USAGE: &str = "brain add-source <subject> <file|folder|url>";
    let flags = [ABOUT, &["--external", "--title="]].concat();
    let args = read(words, &flags, 2..=2, USAGE)?;
    let brain = meant(None)?;
    let target = match args.named()[1].as_str() {
        url if url.contains("://") => url.to_owned(),
        file => {
            brain.here().map_err(|error| {
                Failed::said(format!(
                    "{}; add a file there, or a web address from here",
                    error.message
                ))
            })?;
            let file = (Path::new(file).canonicalize())
                .map_err(|error| Failed::usage(format!("{file}: {error}")))?;
            (file.to_str().map(str::to_owned))
                .ok_or_else(|| Failed::usage(format!("{}: is not UTF-8", file.display())))?
        }
    };
    let request = SourceAdd {
        subject: args.named()[0].clone(),
        target,
        title: args.value("--title").map(str::to_owned),
        external: args.has("--external"),
        about: about(&args),
    };
    let made = brain.call(&request).await?;
    let was_there = if made.was_there {
        "already stored: "
    } else {
        ""
    };
    print(&args, &made, format!("{was_there}{}", made.file))?;
    Ok(ExitCode::SUCCESS)
}

pub async fn history(words: &[String]) -> Result<ExitCode, Failed> {
    const USAGE: &str = "name a page: its slug, path, title or an alias";
    let args = read(words, &["--limit=", "--at="], 1..=usize::MAX, USAGE)?;
    let page = args.named().join(" ");
    let brain = meant(None)?;
    if let Some(commit) = args.value("--at") {
        let commit = commit.to_owned();
        let shown = brain.call(&PageVersionShow { page, commit }).await?;
        let text = shown.text.strip_suffix('\n').unwrap_or(&shown.text);
        print(&args, &shown, text.to_owned())?;
        return Ok(ExitCode::SUCCESS);
    }
    let limit = (args.number("--limit")?)
        .map(|limit| usize::try_from(limit).map_err(|_| Failed::usage("--limit is from 1 to 1000")))
        .transpose()?;
    let listed = brain.call(&PageHistory { page, limit }).await?;
    print(&args, &listed, show::history(&listed))?;
    Ok(ExitCode::SUCCESS)
}

pub async fn kept(words: &[String]) -> Result<ExitCode, Failed> {
    let args = read(words, &["--clear", "--discard="], 0..=0, "")?;
    let brain = meant(None)?;
    let edit = args.value("--discard").map(str::to_owned);
    if !args.has("--clear") && edit.is_none() {
        let listed = brain.call(&KeptList {}).await?;
        print(&args, &listed, show::kept(&listed))?;
        return Ok(ExitCode::SUCCESS);
    }
    if args.has("--clear") && edit.is_some() {
        return Err(Failed::usage("say one of --clear and --discard <edit>"));
    }
    let cleared = brain.call(&KeptClear { edit }).await?;
    print(&args, &cleared, show::cleared(&cleared))?;
    Ok(match cleared.stayed.is_empty() {
        true => ExitCode::SUCCESS,
        false => ExitCode::from(NOT_SO),
    })
}

pub async fn signs(words: &[String]) -> Result<ExitCode, Failed> {
    let args = read(words, &["--holds=", "--by="], 0..=0, "")?;
    let own = |flag| args.value(flag).map(str::to_owned);
    let left = match (own("--holds"), own("--by")) {
        (Some(id), by) => meant(None)?.call(&SignJudge { id, by }).await?,
        (None, None) => meant(None)?.call(&SignList {}).await?,
        (None, Some(_)) => return Err(Failed::usage("--by goes with --holds SIGN")),
    };
    print(&args, &left, show::signs(&left))?;
    Ok(ExitCode::SUCCESS)
}

pub async fn status(words: &[String]) -> Result<ExitCode, Failed> {
    let args = read(words, &[], 0..=0, "")?;
    let status = meant(None)?.call(&StatusShow {}).await?;
    print(&args, &status, show::status(&status))?;
    Ok(ExitCode::SUCCESS)
}

pub async fn tend(words: &[String]) -> Result<ExitCode, Failed> {
    const USAGE: &str = "brain tend, or brain tend now [JOB] [--dry-run]";
    let args = read(words, &["--dry-run"], 0..=2, USAGE)?;
    let trial = args.has("--dry-run");
    let shown = match args.named() {
        [] if !trial => meant(None)?.call(&TendingShow {}).await?,
        [now, job @ ..] if now == "now" => {
            let job = job.first().cloned();
            meant(None)?.call(&TendingRun { job, trial }).await?
        }
        _ => return Err(Failed::usage(USAGE)),
    };
    print(&args, &shown, show::tending(&shown, trial))?;
    let has_failed = |job: &TendingJob| job.last.as_ref().is_some_and(|last| last.fault.is_some());
    Ok(match shown.jobs.iter().any(has_failed) {
        false => ExitCode::SUCCESS,
        true => ExitCode::from(NOT_SO),
    })
}

pub async fn pull(words: &[String]) -> Result<ExitCode, Failed> {
    let args = read(words, &[], 0..=0, "")?;
    let pulled = meant(None)?.call(&PagePull {}).await?;
    print(&args, &pulled, show::pulled(&pulled))?;
    Ok(match pulled.unpushed {
        None => ExitCode::SUCCESS,
        Some(_) => ExitCode::from(NOT_SO),
    })
}

pub async fn settle(words: &[String]) -> Result<ExitCode, Failed> {
    const USAGE: &str = "brain settle <write> --finish|--undo|--keep";
    let args = read(words, &["--finish", "--undo", "--keep"], 1..=1, USAGE)?;
    let how = match (args.has("--finish"), args.has("--undo"), args.has("--keep")) {
        (true, false, false) => Settling::Finish,
        (false, true, false) => Settling::Undo,
        (false, false, true) => Settling::Keep,
        _ => return Err(Failed::usage(USAGE)),
    };
    let id = args.named()[0].clone();
    let brain = meant(None)?;
    let answer = brain
        .call(&WriteSettle {
            id,
            how,
            local: is_local(),
        })
        .await?;
    written(&brain, &args, &answer, "settled")
}
