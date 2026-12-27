//! `brain connector`: which chats outside this machine may use the brain,
//! and for what.

use std::process::ExitCode;

use ahjo_core::connector::{Connector, ConnectorAdd, ConnectorList, ConnectorRevoke, May};
use ahjo_node_kit::product::{Args, BRAIN, Instance};

use crate::{COMMON, Failed, meant, print};

const USAGE: &str = "usage: brain connector add NAME --may read,ask,write [--days N] | list | \
                     revoke NAME";

/// Whether `words` only read.
pub fn is_list(words: &[String]) -> bool {
    words.first().is_some_and(|word| word == "list")
}

pub async fn run(words: &[String]) -> Result<ExitCode, Failed> {
    let Some((what, rest)) = words.split_first() else {
        return Err(Failed::usage(USAGE));
    };
    match what.as_str() {
        "add" => {
            add(Args::read(
                rest,
                &[&["--may=", "--days="], COMMON],
                1..=1,
                USAGE,
            )?)
            .await?
        }
        "list" => list(Args::read(rest, &[COMMON], 0..=0, USAGE)?).await?,
        "revoke" => revoke(Args::read(rest, &[COMMON], 1..=1, USAGE)?).await?,
        _ => return Err(Failed::usage(USAGE)),
    }
    Ok(ExitCode::SUCCESS)
}

async fn add(args: Args) -> Result<(), Failed> {
    let may = args.value("--may").ok_or_else(|| {
        Failed::usage(
            "say what the chat may do with --may: read, ask, write (which includes read), or \
             several, as read,ask",
        )
    })?;
    let may = (may.split(','))
        .map(|word| {
            (May::ALL.into_iter())
                .find(|may| may.word() == word.trim())
                .ok_or_else(|| {
                    Failed::usage(format!("--may takes read, ask and write, not {word:?}"))
                })
        })
        .collect::<Result<_, _>>()?;
    let days = (args.number("--days")?)
        .map(|days| u32::try_from(days).map_err(|_| Failed::usage("--days is a number of days")))
        .transpose()?;
    let instance = meant(None)?;
    let added = instance
        .call(&ConnectorAdd {
            name: args.named()[0].clone(),
            may,
            days,
        })
        .await?;
    let Connector { name, expires, .. } = &added.connector;
    let words = format!(
        "{name} may {} until {}. Its token, which is shown only now:\n\n{}\n\n{}",
        may_do(&added.connector),
        day(expires),
        added.token,
        match &added.url {
            Some(url) =>
                format!("It sends that to {url} as the header Authorization: Bearer TOKEN."),
            None => closed(&instance),
        }
    );
    print(&args, &added, words)
}

async fn list(args: Args) -> Result<(), Failed> {
    let instance = meant(None)?;
    let listed = instance.call(&ConnectorList {}).await?;
    let mut lines: Vec<String> = listed.connectors.iter().map(line).collect();
    if lines.is_empty() {
        lines.push("No chat outside this machine may use this brain.".into());
    }
    lines.push(match &listed.url {
        Some(url) => format!("Chats are answered at {url}."),
        None => closed(&instance),
    });
    print(&args, &listed, lines.join("\n"))
}

async fn revoke(args: Args) -> Result<(), Failed> {
    let name = args.named()[0].clone();
    let revoked = meant(None)?.call(&ConnectorRevoke { name }).await?;
    let words = format!(
        "{} may not use this brain any more. Nothing it asks from now on is answered.",
        revoked.connector.name
    );
    print(&args, &revoked, words)
}

fn line(one: &Connector) -> String {
    let state = match (&one.revoked, one.works) {
        (Some(at), _) => format!("revoked {}", day(at)),
        (None, true) => format!("until {}", day(&one.expires)),
        (None, false) => format!("ended {}", day(&one.expires)),
    };
    let used = match &one.used {
        Some(at) => format!("last used {}", at.get(..16).unwrap_or(at).replace('T', " ")),
        None => "never used".into(),
    };
    format!("{}  {}  {state}  {used}", one.name, may_do(one))
}

fn may_do(one: &Connector) -> String {
    let words: Vec<&str> = (May::ALL.into_iter())
        .filter(|&does| one.may.iter().any(|may| may.covers(does)))
        .map(May::word)
        .collect();
    words.join(", ")
}

/// The day of a time as the server writes it.
fn day(time: &str) -> &str {
    time.get(..10).unwrap_or(time)
}

/// What to do before a chat can reach the brain at all.
fn closed(instance: &Instance) -> String {
    let file = match instance.here() {
        Ok(_) => instance.config.file().display().to_string(),
        Err(_) => "the brain's file on the machine it runs on".into(),
    };
    format!(
        "This brain answers no chats yet: put connectors = \"127.0.0.1:{}\" under [server] in \
         {file}, and start its server again.",
        BRAIN.port + 1
    )
}
