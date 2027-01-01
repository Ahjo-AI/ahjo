//! `brain`: Ahjo Brain's server, and the command line an agent reads and
//! writes the brain through. Its output and exit codes are what agents and scripts act
//! on: 0 done; 1 no such page, a check that found problems, or a command
//! that failed; 2 the command line was wrong.

mod connector;
mod show;
mod take_out;
mod used;
mod write;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use ahjo_brain_contract::pages::{
    DaySpan, Direction, EntityList, EntityShow, MapShow, NameList, PageCheck, PageSearch, PageShow,
    QuestionAsk, RelationList, SpanShow, SpanSumUp, UNKNOWN_PAGE,
};
use ahjo_brain_server::{LISTING, Places, repair};
use ahjo_core::Error;
use ahjo_node_kit::product::{Args, BRAIN, BadWords, Instance, serve};
use ahjo_node_kit::serve::stopped;
use jiff::ToSpan;
use jiff::civil::Date;
use serde::Serialize;
use serde_json::json;

const USAGE: &str = "brain: read what is known, and write it down.

usage:
  brain map [FACET]                       the pages by facet, with their summaries
  brain search WORDS [--COLLECTION|--expired] [--kind KIND] [--facet FACET] [--about NAME]...
               [--limit N] [--brief]      the pages that hold the words, best first; in one
                                          folder at the top, such as --notes, or in the archive;
                                          --about: only those that go by NAME, a project, subject,
                                          facet or origin, and by each one given; the answer says how
                                          many that is
                                          Among hits, exact page names follow numbered records.
                                          A question, or words that no page matches closely, also
                                          finds pages by meaning, shown as weak.
                                          With only weak leads, text shortens entries after the third.
                                          --brief: a line each, with the section that matches and its
                                          words, if one does; what else is said on error output
  brain search --about                    the names there are, with how many pages go by each
  brain show PAGE [--section NAME]        a page, what it names and what names it; or only the section
                                          that brain search named, and how much of the page that is
  brain ask QUESTION                      the answer from the pages, each claim with the words of the
                                          page it rests on, or that the brain does not hold it. Your
                                          own Claude Code or Codex, where the server is, reads them
  brain relations PAGE [--out|--in] [--hops 1|2]
                                          its typed relationships, and the pages that hold them
  brain entity [NAME] [--type TYPE]       the Entities the pages declare; with a name, that one
                                          and the pages that link to it
  brain check [--staged]                  broken links, unreadable front matter, dates, and what
                                          this brain asks of its pages; --staged: only what
                                          involves the pages staged in Git
  brain commit -m MESSAGE PATHS|--all     check these changed files, deleted ones included, and
                                          commit them to Git; what others have changed or staged
                                          stays as it is. PATHS are from the top of the brain
  brain write PATH -m MESSAGE --new|--base VERSION|--replace [--file FILE]
                                          write a whole page, from FILE or from input, and commit it:
                                          a new one, one made from the VERSION that brain show
                                          gave, or over whatever is there;
                                          --new --replace: over whatever is there, or as a new one
  brain edit PAGE -m MESSAGE --old TEXT --new TEXT ...
                                          replace TEXT, which the page has exactly once, and commit it
  brain move PAGE PATH -m MESSAGE --base VERSION
                                          move or rename a page with the links to it, and commit that
  brain delete PAGE -m MESSAGE --base VERSION
                                          delete a page that nothing links to, and commit that
  brain take-out PAGE|FINGERPRINT         take an original out for good, for the user alone and only in
                                          a terminal: its page, its file, the text made from it, what
                                          the search index and the backup hold of it. Says
                                          first what goes and which pages link to it, and asks for its
                                          name; one that was cut off is finished by the next
  brain new KIND SUBJECT TITLE [--summary S] [--facets A,B] [--aliases A,B] [--origin O] [--expires DAY|90d]
                                          make a page to write in, where this brain has such pages;
                                          commit it once it is written
  brain add-source SUBJECT FILE|FOLDER|URL [--external] [--title T] [flags of new]
                                          store a file once and make the page that says what it is;
                                          --external, and a folder: say where it is, do not copy it
  brain history PAGE [--limit N]          its versions in Git, also from before it was moved
  brain history PAGE --at COMMIT          the page as that commit made it
  brain days [PAGE] [--from DAY] [--to DAY] [--zone ZONE]
                                          the pages made, changed, moved and deleted between two days,
                                          both included: the last 30 when not said, in this machine's
                                          time zone or in ZONE; with a page, its commits and who each
                                          says made it, and with --json its text at the two ends
  brain sum-up [--from DAY] [--to DAY] [--zone ZONE]
                                          what the changes of those days add up to: what they made
                                          untrue and what is new, each with the words of its page.
                                          Your own Claude Code or Codex, where the server is, reads
                                          the words that changed, and writes nothing into the brain
  brain kept                              the files that writes replaced, which are kept: an editor
                                          with a page open can still save into its old file. Lists
                                          such edits, and writes that wait to be settled
  brain kept --clear|--discard EDIT       remove for good the kept files that are as they were
                                          committed, or one edit
  brain settle WRITE --finish|--undo|--keep
                                          end a write that met somebody's edit: do it, have the
                                          files as last committed, or leave them as they are
  brain status                            what needs you: commits that could not be pushed, a lock Git left
                                          that stops pulls or keeps it from packing, writes that wait to be
                                          settled, edits that are kept, and a backup of the
                                          originals that has not succeeded for two days
  brain signs                             signs that a page may be wrong, each with its line, why and
                                          since when: links to what is gone, and to a desk ask that
                                          was answered again after the line was written
  brain signs --holds SIGN [--by NAME]    say that the page still holds all the same: the sign is listed
                                          no more until its paragraph changes, or what it points at
  brain tend                              what the gardener does each day, and how that last ended
  brain tend now [JOB] [--dry-run]        have it work now; --dry-run: say what it would do
  brain pull                              merge what the remote has and this brain lacks, then push;
                                          use it and not git pull, which commits may fall inside of
  brain repair                            with the server stopped, settle what a commit or a write that
                                          was interrupted left; the server does so too when it starts
  brain where [--pages|--sources|--index] where its folders are; with a flag, that one bare path
  brain serve [NAME|FILE]                 run a brain server here, in the foreground
  brain serve --dev [FOLDER]              run one of its own for development (default ./.brain-dev)
  brain connector add NAME --may read,ask,write [--days N]
                                          let a chat outside this machine, such as ChatGPT, use the
                                          brain for what you name, and get its token; write
                                          includes read
  brain connector list                    those chats, what each may do and when it was last used
  brain connector revoke NAME             end a chat's use of the brain, at once and for good
  brain mcp                               the brain as tools for an agent, over stdio: an agent
                                          starts it, as in claude mcp add brain -- brain mcp
  brain --version                         this build's version

PAGE is a page's slug, its path in the brain, its title or an alias. Every command but serve,
mcp and take-out takes --json for the whole answer. What a brain asks of its pages is in its own
brain.toml.

A program named as this brain's settings file but ending in .used, beside it, is handed a line of
JSON for each search, show, ask, new page and commit. Without one, no record is kept of them;
with BRAIN_READ_ONLY=1 it is told nothing.

AHJO_BRAIN names the server's instance, or its file, where this machine has several.
BRAIN_READ_ONLY=1 refuses every command that changes the brain. BRAIN_NO_SYNC=1 commits without
pushing: the commit goes with the next one that is pushed, or with brain pull.";

/// Commands that only read.
const READS: &[&str] = &[
    "map",
    "show",
    "relations",
    "entity",
    "check",
    "where",
    "search",
    "ask",
    "history",
    "days",
    "sum-up",
    "status",
];

#[tokio::main]
async fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let run = match words.split_first() {
        None => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some((command, _)) if ["--version", "-V"].contains(&command.as_str()) => {
            println!("brain {}", ahjo_node_kit::VERSION);
            return ExitCode::SUCCESS;
        }
        Some((command, _)) if ["help", "--help", "-h"].contains(&command.as_str()) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some((_, rest)) if rest.iter().any(|word| word == "--help" || word == "-h") => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some((command, rest)) => run(command, rest).await,
    };
    match run {
        Ok(code) => code,
        Err(failed) => {
            eprintln!("brain: {}", failed.message);
            // At once: a name lookup that hangs would hold a return up.
            std::process::exit(failed.code.into())
        }
    }
}

/// What goes to error output, and the exit code.
struct Failed {
    message: String,
    code: u8,
}

impl Failed {
    fn usage(message: impl std::fmt::Display) -> Failed {
        Failed {
            message: message.to_string(),
            code: 2,
        }
    }

    fn said(message: impl std::fmt::Display) -> Failed {
        Failed {
            message: message.to_string(),
            code: 1,
        }
    }
}

impl From<BadWords> for Failed {
    fn from(BadWords(why): BadWords) -> Failed {
        Failed::usage(why)
    }
}

impl From<Error> for Failed {
    fn from(error: Error) -> Failed {
        match error.code.as_str() {
            "bad_request" => Failed::usage(error.message),
            _ => Failed::said(error.message),
        }
    }
}

/// An answer that is no failure and yet not what was hoped for.
const NOT_SO: u8 = 1;

const COMMON: &[&str] = &["--json"];

async fn run(command: &str, words: &[String]) -> Result<ExitCode, Failed> {
    let is_read_only = std::env::var("BRAIN_READ_ONLY").is_ok_and(|set| set == "1");
    let is_map_write = command == "map" && words.iter().any(|word| word == "--write");
    let is_list = ["kept", "signs", "tend"].contains(&command)
        && words.iter().all(|word| word == "--json")
        || command == "connector" && connector::is_list(words);
    if is_read_only && (is_map_write || !(is_list || READS.contains(&command))) {
        let write = if is_map_write { " --write" } else { "" };
        return Err(Failed::usage(format!(
            "BRAIN_READ_ONLY=1 refuses {command}{write}"
        )));
    }
    let a_page = "name a page: its slug, path, title or an alias";
    match command {
        "serve" => serve_here(words).await,
        "mcp" => match words {
            [] => Ok(meant(None)?.mcp().await.map(|()| ExitCode::SUCCESS)?),
            _ => Err(Failed::usage("usage: brain mcp")),
        },
        "where" => {
            let flags = &["--pages", "--sources", "--index"];
            where_it_is(Args::read(words, &[flags, COMMON], 0..=0, "")?)
        }
        "show" => {
            show(Args::read(
                words,
                &[&["--section="], COMMON],
                1..=usize::MAX,
                a_page,
            )?)
            .await
        }
        "search" => search(words).await,
        "relations" => {
            let flags = &["--out", "--in", "--hops="];
            relations(Args::read(words, &[flags, COMMON], 1..=usize::MAX, a_page)?).await
        }
        "entity" => {
            entity(Args::read(
                words,
                &[&["--type="], COMMON],
                0..=usize::MAX,
                "",
            )?)
            .await
        }
        _ if is_map_write => Err(not_yet("map --write")),
        "map" => map(Args::read(words, &[COMMON], 0..=1, "")?).await,
        "check" => check(Args::read(words, &[&["--staged"], COMMON], 0..=0, "")?).await,
        "commit" => write::commit(words).await,
        "repair" => mend(Args::read(words, &[COMMON], 0..=0, "")?),
        "write" => write::page(words).await,
        "edit" => write::edit(words).await,
        "delete" => write::delete(words).await,
        "take-out" => take_out::run(words).await,
        "move" => write::move_page(words).await,
        "new" => write::new(words).await,
        "add-source" => write::add_source(words).await,
        "history" => write::history(words).await,
        "days" => days(words).await,
        "sum-up" => sum_up(words).await,
        "kept" => write::kept(words).await,
        "signs" => write::signs(words).await,
        "settle" => write::settle(words).await,
        "status" => write::status(words).await,
        "tend" => write::tend(words).await,
        "pull" => write::pull(words).await,
        "connector" => connector::run(words).await,
        "ask" => {
            let what = "say what you want to know";
            ask(Args::read(words, &[COMMON], 1..=usize::MAX, what)?).await
        }
        "reads" | "sessions" | "transcripts" => Err(Failed::said(format!(
            "{command} reads agents' session transcripts, which is not part of Ahjo Brain"
        ))),
        _ => Err(Failed::usage(format!(
            "there is no {command}; brain --help lists the commands"
        ))),
    }
}

fn not_yet(command: &str) -> Failed {
    Failed::said(format!("this brain does not have {command} yet"))
}

/// The brain this command means. A script made for another program names its
/// folder in `BRAIN_ROOT`: it must not act on a brain it did not mean.
fn meant(named: Option<&str>) -> Result<Instance, Failed> {
    let instance = Instance::find(BRAIN, named)?;
    let Some(root) = std::env::var_os("BRAIN_ROOT").filter(|root| !root.is_empty()) else {
        return Ok(instance);
    };
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let root = PathBuf::from(root);
    let pages = places(&instance)?.pages;
    match real(&root) == real(&pages) {
        true => Ok(instance),
        false => Err(Failed::usage(format!(
            "BRAIN_ROOT is {}, and this brain's pages are in {}; AHJO_BRAIN names another brain",
            root.display(),
            pages.display()
        ))),
    }
}

/// Its folders, known only on the machine it is on.
fn places(instance: &Instance) -> Result<Places, Failed> {
    let here = instance.here().map_err(|error| {
        Failed::said(format!(
            "{}; its pages are there, and brain show reads one from here",
            error.message
        ))
    })?;
    Ok(Places::read(&instance.config, &here.data)?)
}

/// Prints `words`, or the whole `answer` when asked for JSON.
fn print(args: &Args, answer: &impl Serialize, words: String) -> Result<(), Failed> {
    use std::io::Write;
    let text = match args.has("--json") {
        true => serde_json::to_string(answer).map_err(Failed::said)?,
        false => words,
    };
    writeln!(std::io::stdout(), "{text}").map_err(Failed::said)
}

async fn serve_here(words: &[String]) -> Result<ExitCode, Failed> {
    let instance = match words {
        [] => meant(None)?,
        [dev] if dev == "--dev" => Instance::dev(BRAIN, Path::new(".brain-dev"))?,
        [dev, folder] if dev == "--dev" => Instance::dev(BRAIN, Path::new(folder))?,
        [named] if !named.starts_with('-') => meant(Some(named))?,
        _ => {
            return Err(Failed::usage(
                "usage: brain serve [NAME|FILE|--dev [FOLDER]]",
            ));
        }
    };
    let server =
        (serve(&instance, &[LISTING]).await).map_err(|error| Failed::said(format!("{error:#}")))?;
    if words.first().is_some_and(|word| word == "--dev") {
        println!(
            "A development brain, whose pages are in {}. In the shell where you use it, run:\n{}",
            places(&instance)?.pages.display(),
            instance.pointer()
        );
    }
    stopped().await;
    (server.stop().await).map_err(|error| Failed::said(format!("{error:#}")))?;
    Ok(ExitCode::SUCCESS)
}

fn where_it_is(args: Args) -> Result<ExitCode, Failed> {
    let Places {
        pages,
        sources,
        index,
        ..
    } = places(&meant(None)?)?;
    let all = [("pages", pages), ("sources", sources), ("index", index)];
    let mut asked = all
        .iter()
        .filter(|(name, _)| args.has(&format!("--{name}")));
    let words = match (asked.next(), asked.next()) {
        (Some(_), Some(_)) => {
            return Err(Failed::usage(
                "where takes one of --pages, --sources, --index",
            ));
        }
        (Some((_, one)), None) => one.display().to_string(),
        (None, _) => (all.iter())
            .map(|(name, place)| format!("{:<8} {}", format!("{name}:"), place.display()))
            .collect::<Vec<_>>()
            .join("\n"),
    };
    let answer: std::collections::BTreeMap<_, _> = all.iter().cloned().collect();
    print(&args, &answer, words)?;
    Ok(ExitCode::SUCCESS)
}

/// What a command says of a page that is not there.
fn no_page(args: &Args, name: &str) -> Result<ExitCode, Failed> {
    let said = format!("No page \"{name}\". Try `brain search {name}`.");
    // Who reads JSON gets no prose in its place.
    if args.has("--json") {
        return Err(Failed::said(said));
    }
    println!("{said}");
    Ok(ExitCode::from(NOT_SO))
}

async fn show(args: Args) -> Result<ExitCode, Failed> {
    let page = args.named().join(" ");
    let asked = PageShow {
        page: page.clone(),
        section: args.value("--section").map(str::to_owned),
    };
    let brain = meant(None)?;
    let answer = brain.call(&asked).await;
    let is_unknown = matches!(&answer, Err(error) if error.code == UNKNOWN_PAGE);
    let found = match &answer {
        Ok(shown) => Some(1 + shown.others.len()),
        Err(_) => is_unknown.then_some(0),
    };
    if let Some(found) = found {
        used::tell(&brain, json!({"cmd": "show", "slug": page, "found": found}));
    }
    if is_unknown {
        return no_page(&args, &page);
    }
    let shown = answer?;
    print(&args, &shown, show::page(&page, &shown))?;
    Ok(ExitCode::SUCCESS)
}

async fn search(words: &[String]) -> Result<ExitCode, Failed> {
    const FLAGS: &[&str] = &[
        "--in=",
        "--kind=",
        "--facet=",
        "--about=",
        "--limit=",
        "--expired",
        "--all",
        "--brief",
    ];
    // A brain's collections are its own, so --notes is --in=notes.
    let is_known =
        |flag: &str| (FLAGS.iter().chain(COMMON)).any(|known| known.trim_end_matches('=') == flag);
    let words: Vec<String> = (words.iter())
        .map(|word| match word.strip_prefix("--") {
            Some(name) if !name.is_empty() && !name.contains('=') && !is_known(word) => {
                format!("--in={name}")
            }
            _ => word.clone(),
        })
        .collect();
    if words.iter().any(|word| word == "--about")
        && words
            .iter()
            .all(|word| word == "--about" || word == "--json")
    {
        let args = Args::read(&words, &[&["--about"], COMMON], 0..=0, "")?;
        let names = meant(None)?.call(&NameList {}).await?;
        print(&args, &names, show::names(&names))?;
        return Ok(ExitCode::SUCCESS);
    }
    let args = Args::read(
        &words,
        &[FLAGS, COMMON],
        1..=usize::MAX,
        "name what to find",
    )
    .map_err(|bad| match bad.0.as_str() {
        "--about needs a value" => {
            BadWords(format!("{}: `brain search --about` lists the names", bad.0))
        }
        _ => bad,
    })?;
    let limit = (args.number("--limit")?)
        .map(|limit| usize::try_from(limit).map_err(|_| Failed::usage("--limit is from 1 to 100")))
        .transpose()?;
    let own = |flag| args.value(flag).map(str::to_owned);
    if args.values("--in").count() + usize::from(args.has("--expired")) > 1 {
        return Err(Failed::usage(
            "search one collection, or --expired, or neither for all that hold",
        ));
    }
    let asked = args.named().join(" ");
    let request = PageSearch {
        words: asked.clone(),
        kind: own("--kind"),
        facet: own("--facet"),
        about: args.values("--about").map(str::to_owned).collect(),
        collection: own("--in"),
        expired: args.has("--expired"),
        limit,
    };
    let brain = meant(None)?;
    let found = brain.call(&request).await?;
    if !request.about.is_empty() && found.covered.is_none() {
        return Err(Failed::usage(
            "this brain's server is older and searches everything: leave out --about",
        ));
    }
    let top: Vec<&str> = (found.found.iter().take(3))
        .map(|one| one.page.slug.as_str())
        .collect();
    let mut what = json!({
        "cmd": "search",
        "query": asked,
        "collection": if request.expired { Some("expired") } else { request.collection.as_deref() },
        "results": found.found.len(),
        "has_match": found.has_match,
        "top": top,
    });
    if !request.about.is_empty() {
        what["about"] = json!(request.about);
    }
    used::tell(&brain, what);
    let mut notes = show::of_search(&asked, &request.about, &found);
    let shorten =
        !found.has_match && limit.is_none() && !args.has("--json") && found.found.len() > 3;
    if shorten {
        notes.push(format!(
            "After the first 3 weak leads, only titles. Use --limit {} for details.",
            found.found.len()
        ));
    }
    let is_brief = args.has("--brief");
    let mut lines = Vec::new();
    if is_brief && !args.has("--json") {
        notes.iter().for_each(|note| eprintln!("{note}"));
    } else {
        lines.extend(notes);
    }
    lines.extend(
        found
            .found
            .iter()
            .enumerate()
            .map(|(at, one)| show::found(one, is_brief, shorten && at >= 3)),
    );
    if args.has("--json") || !lines.is_empty() {
        print(&args, &found, lines.join("\n"))?;
    }
    Ok(ExitCode::SUCCESS)
}

async fn ask(args: Args) -> Result<ExitCode, Failed> {
    let question = args.named().join(" ");
    let brain = meant(None)?;
    let request = QuestionAsk { question };
    let answered = brain.call(&request).await;
    let what = json!({"cmd": "ask", "q": request.question, "ok": answered.is_ok()});
    used::tell(&brain, what);
    let answered = answered?;
    print(&args, &answered, show::answer(&answered))?;
    Ok(match answered.claims.is_empty() {
        true => ExitCode::from(NOT_SO),
        false => ExitCode::SUCCESS,
    })
}

/// How many days `brain days` tells of when not told which.
const DAYS: i64 = 30;

/// What says which days.
const SPAN: &[&str] = &["--from=", "--to=", "--zone="];

/// The days that `args` ask about.
fn span(args: &Args) -> Result<DaySpan, Failed> {
    let own = |flag| args.value(flag).map(str::to_owned);
    let zone = match own("--zone") {
        Some(zone) => zone,
        None => (jiff::tz::TimeZone::system().iana_name().map(str::to_owned)).ok_or_else(|| {
            Failed::usage("this machine names no time zone; say one, as --zone Europe/Helsinki")
        })?,
    };
    let from = match (own("--from"), own("--to")) {
        (Some(from), _) => Some(from),
        // A day that does not read is the server's to refuse.
        (None, Some(to)) => to.parse::<Date>().ok().map(first_day),
        (None, None) => Some(first_day(
            jiff::Zoned::now()
                .in_tz(&zone)
                .map_or_else(|_| jiff::Zoned::now().date(), |now| now.date()),
        )),
    };
    Ok(DaySpan {
        from,
        to: own("--to"),
        zone,
    })
}

async fn sum_up(words: &[String]) -> Result<ExitCode, Failed> {
    let args = Args::read(words, &[SPAN, COMMON], 0..=0, "")?;
    let request = SpanSumUp {
        span: span(&args)?,
        key: None,
    };
    let summed = meant(None)?.call(&request).await?;
    print(&args, &summed, show::summed(&summed))?;
    Ok(match summed.changed.is_empty() && summed.new.is_empty() {
        true => ExitCode::from(NOT_SO),
        false => ExitCode::SUCCESS,
    })
}

async fn days(words: &[String]) -> Result<ExitCode, Failed> {
    let args = Args::read(words, &[SPAN, COMMON], 0..=usize::MAX, "")?;
    let request = SpanShow {
        span: span(&args)?,
        page: Some(args.named().join(" ")).filter(|page| !page.is_empty()),
    };
    let shown = match meant(None)?.call(&request).await {
        Err(error) if error.code == UNKNOWN_PAGE => {
            return no_page(&args, request.page.as_deref().unwrap_or_default());
        }
        shown => shown?,
    };
    print(&args, &shown, show::span(&shown, request.page.is_some()))?;
    Ok(ExitCode::SUCCESS)
}

/// The first of the [`DAYS`] that end on `to`.
fn first_day(to: Date) -> String {
    to.saturating_sub((DAYS - 1).days()).to_string()
}

async fn relations(args: Args) -> Result<ExitCode, Failed> {
    let page = args.named().join(" ");
    let direction = match (args.has("--out"), args.has("--in")) {
        (true, true) => {
            return Err(Failed::usage(
                "--out and --in exclude each other; give neither for both",
            ));
        }
        (true, false) => Some(Direction::Out),
        (false, true) => Some(Direction::In),
        (false, false) => None,
    };
    let hops = match args.number("--hops")? {
        None => None,
        Some(1) => Some(1),
        Some(2) => Some(2),
        Some(_) => return Err(Failed::usage("--hops is 1 or 2")),
    };
    let request = RelationList {
        page: page.clone(),
        direction,
        hops,
    };
    let listed = match meant(None)?.call(&request).await {
        Err(error) if error.code == UNKNOWN_PAGE => return no_page(&args, &page),
        listed => listed?,
    };
    let words = show::relations(&listed, direction);
    print(&args, &listed.relations, words)?;
    Ok(ExitCode::SUCCESS)
}

async fn entity(args: Args) -> Result<ExitCode, Failed> {
    let name = args.named().join(" ");
    let entity = args.value("--type").map(str::to_owned);
    let brain = meant(None)?;
    if name.is_empty() {
        let listed = brain
            .call(&EntityList {
                entity: entity.clone(),
            })
            .await?;
        let words = show::entities(&listed.entities, entity.as_deref());
        print(&args, &listed.entities, words)?;
        return Ok(ExitCode::SUCCESS);
    }
    let request = EntityShow {
        name: name.clone(),
        entity,
    };
    let found = brain.call(&request).await?.entities;
    print(&args, &found, show::entity(&name, &found))?;
    Ok(match found.len() {
        1 => ExitCode::SUCCESS,
        _ => ExitCode::from(NOT_SO),
    })
}

async fn map(args: Args) -> Result<ExitCode, Failed> {
    let facet = args.named().first().cloned();
    let shown = meant(None)?.call(&MapShow { facet }).await?;
    print(&args, &shown, shown.text.clone())?;
    Ok(ExitCode::SUCCESS)
}

async fn check(args: Args) -> Result<ExitCode, Failed> {
    let brain = meant(None)?;
    let paths = match args.has("--staged") {
        true => Some(staged(&places(&brain)?.pages)?),
        false => None,
    };
    let checked = brain.call(&PageCheck { paths }).await?;
    print(&args, &checked, show::checked(&checked))?;
    Ok(match checked.problems.is_empty() {
        true => ExitCode::SUCCESS,
        false => ExitCode::from(NOT_SO),
    })
}

fn mend(args: Args) -> Result<ExitCode, Failed> {
    let instance = meant(None)?;
    let _held = instance.hold()?;
    let settled = repair(&places(&instance)?)?;
    let words = settled
        .clone()
        .unwrap_or_else(|| "nothing to repair".into());
    let answer = std::collections::BTreeMap::from([("settled", settled)]);
    print(&args, &answer, words)?;
    Ok(ExitCode::SUCCESS)
}

/// The files staged in Git under `pages`. Asked here and not by the server:
/// in a commit hook, Git says in this environment which index it means.
fn staged(pages: &Path) -> Result<Vec<String>, Failed> {
    let listed = Command::new("git")
        .arg("-C")
        .arg(pages)
        .args(["diff", "--cached", "--name-only", "--no-renames", "-z"])
        .arg("--relative")
        .output()
        .map_err(|error| Failed::said(format!("git did not run: {error}")))?;
    if !listed.status.success() {
        let said = String::from_utf8_lossy(&listed.stderr);
        return Err(Failed::said(format!(
            "git diff --cached failed: {}",
            said.trim()
        )));
    }
    Ok((String::from_utf8_lossy(&listed.stdout).split('\0'))
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect())
}
