//! `desk`: Ahjo Desk's server, and the command line an agent asks through.
//! Its output, errors and exit codes are what agents act on: 0 done, 1 the
//! command failed, 2 the command line was wrong or `wait` ran out of time.

mod check;
mod draft;
mod media;
mod session;

use std::collections::HashMap;
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use ahjo_core::{Error, TypedCommand};
use ahjo_desk_contract::{
    Ask, AskAnswer, AskCheck, AskComment, AskCreate, AskDone, AskDraw, AskEnd, AskLine, AskList,
    AskSearch, AskShow, AskTake, AskWait, Attachment, AttachmentList, AttachmentsListed,
    DeliveryDrop, DeliveryRetry, DeskBackup, DeskFind, DraftMedia, DrawnPicture, End, InboxList,
    InboxMarkSeen, KINDS, LONGEST_WAIT, NotBackedUp, PageRewrite, Round, Status, Undelivered,
    Verdict,
};
use ahjo_desk_server::{Backed, LISTING, Records};
use ahjo_node_kit::product::{Args, BadWords, DESK, Held, Instance, serve};
use ahjo_node_kit::serve::stopped;
use jiff::Timestamp;
use serde::Serialize;

const USAGE: &str = "desk: put an ask to the user, and read the answer.

usage:
  desk ask --bead ID --title TEXT [...]   post an ask; prints its number and address
  desk ask --file ask.json [...]          the same, from a JSON object
  desk show ID [--round N|--all-rounds]   an ask with its answer
  desk wait ID [--timeout SECONDS]        wait for the answer, then show it
  desk list [--open|--dropped] [--bead ID] [--kind KIND]
                                          one line per ask
  desk inbox [--as READER] [--all]        what changed since READER (default lead) last looked;
                                          --all: every open ask, and READER's place is kept
  desk search WORD...                     asks that hold all these words, on every desk
  desk export [ID]... [--open] [--since TIME]
                                          asks in full, as Markdown
  desk reply ID TEXT [--author NAME]      say something under an ask, as an agent
  desk take ID... [--session NAME]        have the answers to asks told to this session
  desk close ID                           end an ask whose answer is acted on
  desk withdraw ID                        end an ask that no longer stands
  desk done ID                            say a hands job is done: runs its project's check,
                                          and answers the ask when that passes
  desk sync [ID]...                       try again now what did not reach a Bead or the brain;
                                          --drop: give up on what these asks still have to tell
  desk record ID...|--answered            write answered asks' brain pages anew; the desk does
                                          so itself after each answer
  desk answer ID [--pick NAME]...|[--verdict VERDICT] [--comment TEXT] [--round N]
                                          the user's own answer, typed here; an agent never runs it
  desk backup [FOLDER]                    copy every desk of the server, with its files, to a folder
                                          on its machine (default: the one in its settings)
  desk restore FOLDER [NAME|FILE]         fill a desk on this machine from a backup, while its
                                          server is stopped and nothing is on it yet
  desk import FOLDER                      bring in a desk of the program before Ahjo Desk, whose
                                          state.json is in FOLDER: both servers are stopped, and
                                          FOLDER is left as it is
  desk export --state FOLDER              write a desk back for that program, in a new folder
  desk serve [NAME|FILE]                  run a desk server here, in the foreground
  desk serve --dev [FOLDER]               run one of its own for development (default ./.desk-dev)
  desk --version                          this build's version

desk ask takes
  --bead ID  --kind look|decide|do|grill|hands|completion  --title TEXT  --question TEXT
  --recommend TEXT  --option \"NAME — WHY\"  once for each option
  --media FILE...                         pictures, clips or pages: before the first --option
                                          the ask's, after one that option's
  --caption TEXT                          what the last --media shows, in a line
  --compare swipe|fade|side               how two pictures are best compared
  --text FILE                             a Markdown document to read and mark
  --round ID                              a new round of that ask, and in it:
  --reply MARK TEXT  --done MARK          what was done about a mark of the round before
  --ending finished|failed|blocked  --outcome TEXT  --evidence TEXT  --retro TEXT
                                          how the work on a Bead ended, with --kind completion
  --folder FOLDER                         the job's, with in/ and out/ in it, with --kind hands
  --asked-by NAME                         --session NAME: the tmux session to tell
                                          (default: the one this runs in)
  --not-for-chats                         keep the ask from the user's chats, with all its rounds;
                                          one already posted only by a new round (--round)
  --no-review                             post without the check, where the desk has one

A grilling round, several questions at once, goes in a --file: \"questions\" is a list of objects
with title, question, options, media, compare and recommend.

Every command takes --json for the whole answer, and --project DESK where the folder it runs
in does not say which desk. AHJO_DESK names the server's instance, or its file, where this
machine has several.";

/// How long `wait` goes on asking a server that stopped answering, as while
/// it is updated.
const AWAY: Duration = Duration::from_secs(60);

#[tokio::main]
async fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let run = match words.split_first() {
        None => Err(Failed::usage("name a command; desk --help lists them")),
        Some((command, _)) if ["--version", "-V"].contains(&command.as_str()) => {
            println!("desk {}", ahjo_node_kit::VERSION);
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
        Ok(()) => ExitCode::SUCCESS,
        Err(failed) => {
            eprintln!("{}", failed.message);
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
    /// The message without whose it is.
    fn why(&self) -> &str {
        self.message.strip_prefix("desk: ").unwrap_or(&self.message)
    }

    fn usage(message: impl std::fmt::Display) -> Failed {
        Failed {
            message: format!("desk: {message}"),
            code: 2,
        }
    }

    fn said(message: impl std::fmt::Display) -> Failed {
        Failed {
            message: format!("desk: {message}"),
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
        Failed::said(error.message)
    }
}

/// What every command takes.
const COMMON: &[&str] = &["--json", "--project="];

/// Reads `words` for a command that takes these `flags` and `count` words of
/// its own.
fn read(words: &[String], flags: &'static [&'static str], count: usize) -> Result<Args, BadWords> {
    let missing = "name an ask, such as Q1";
    Args::read(words, &[flags, COMMON], count..=count, missing)
}

/// The ask a command names. Only of one that takes a word.
fn id(args: &Args) -> &str {
    &args.named()[0]
}

async fn run(command: &str, words: &[String]) -> Result<(), Failed> {
    match command {
        "serve" => serve_here(words).await,
        "backup" => backup(Args::read(words, &[&["--json"]], 0..=1, "")?).await,
        "restore" => {
            let missing = "name the folder of a backup";
            restore(&Args::read(words, &[&["--json"]], 1..=2, missing)?)
        }
        "import" => {
            let missing = "name the folder that holds the desk's state.json";
            import(&Args::read(words, &[&["--project="]], 1..=1, missing)?).await
        }
        "ask" => ask(read(words, draft::FLAGS, 0)?).await,
        "answer" => {
            let flags = &["--pick=", "--verdict=", "--comment=", "--round="];
            answer(read(words, flags, 1)?).await
        }
        "show" => show(read(words, &["--round=", "--all-rounds"], 1)?).await,
        "wait" => wait(read(words, &["--timeout="], 1)?).await,
        "list" => {
            let flags = &["--open", "--dropped", "--bead=", "--kind="];
            list(read(words, flags, 0)?).await
        }
        "inbox" => inbox(read(words, &["--as=", "--all"], 0)?).await,
        "reply" => {
            let missing = "name an ask and what to say, such as Q1 \"Done.\"";
            reply(Args::read(
                words,
                &[&["--author="], COMMON],
                2..=2,
                missing,
            )?)
            .await
        }
        "take" => {
            let missing = "name the asks to take, such as Q1 Q2";
            take(Args::read(
                words,
                &[&["--session="], COMMON],
                1..=usize::MAX,
                missing,
            )?)
            .await
        }
        "close" => end(read(words, &[], 1)?, End::Close).await,
        "withdraw" => end(read(words, &[], 1)?, End::Withdraw).await,
        "done" => done(read(words, &[], 1)?).await,
        "search" => {
            let missing = "name the words to find";
            search(Args::read(words, &[COMMON], 1..=usize::MAX, missing)?).await
        }
        "export" if words.iter().any(|word| word.starts_with("--state")) => {
            let flags = &["--state=", "--project="];
            export_state(&Args::read(words, &[flags], 0..=0, "")?)
        }
        "export" => {
            let flags = &["--open", "--since="];
            export(Args::read(words, &[flags, COMMON], 0..=usize::MAX, "")?).await
        }
        "sync" => {
            let flags = &["--drop"];
            sync(Args::read(words, &[flags, COMMON], 0..=usize::MAX, "")?).await
        }
        "record" => {
            let flags = &["--answered"];
            record(Args::read(words, &[flags, COMMON], 0..=usize::MAX, "")?).await
        }
        _ => Err(Failed::usage(format!(
            "there is no {command}; desk --help lists the commands"
        ))),
    }
}

/// The desk a command names, itself or through its surroundings.
fn named(args: &Args) -> Option<String> {
    let set = std::env::var("DESK_PROJECT").ok();
    let named = args.value("--project").map(str::to_owned).or(set);
    named.filter(|named| !named.is_empty())
}

/// The server a command talks to, and the desk it means there.
struct Server {
    instance: Instance,
    user: String,
    desk: Option<String>,
}

impl Server {
    async fn of(args: &Args) -> Result<Server, Failed> {
        let instance = Instance::find(DESK, None)?;
        let named = named(args);
        // The home knows the folders of its own projects, not another
        // machine's.
        let folder = match instance.here() {
            Ok(_) => Some(std::env::current_dir().map_err(Failed::said)?),
            Err(_) => None,
        };
        let request = DeskFind {
            desk: named,
            folder: folder.map(|folder| folder.to_string_lossy().into_owned()),
        };
        let found = instance.call(&request).await?;
        Ok(Server {
            instance,
            user: found.user,
            desk: Some(found.desk),
        })
    }

    async fn call<C: TypedCommand>(&self, request: &C) -> Result<C::Output, Error> {
        self.instance.call(request).await
    }

    /// Prints these rounds of `ask` in words, each with where its marked
    /// pictures and the files that came with its answer are, or `whole` when asked for JSON.
    async fn print(
        &self,
        args: &Args,
        ask: &Ask,
        whole: &Ask,
        rounds: &[&Round],
    ) -> Result<(), Failed> {
        let mut words = Vec::new();
        for round in rounds {
            let mut said = ask.text(round);
            // The files are the home's.
            let is_here = self.instance.here().is_ok();
            if is_here && !args.has("--json") && round.media_marks().next().is_some() {
                let request = AskDraw {
                    desk: self.desk.clone(),
                    id: ask.id.clone(),
                    round: Some(round.round),
                };
                match self.call(&request).await {
                    Ok(drawn) => {
                        for DrawnPicture { media, path } in drawn.pictures {
                            said += &format!("\nComposite {media}: {path}");
                        }
                    }
                    Err(error) => said += &format!("\nComposite unavailable: {}", error.message),
                }
            }
            let has_files = (round.answer.as_ref()).is_some_and(|it| !it.attachments.is_empty());
            if has_files && !args.has("--json") {
                let request = AttachmentList {
                    desk: self.desk.clone(),
                    id: ask.id.clone(),
                    round: Some(round.round),
                };
                match self.call(&request).await {
                    Ok(AttachmentsListed { files }) => {
                        for Attachment { name, path, url } in files {
                            let at = if is_here { path } else { url };
                            said += &format!("\nFile {name}: {at}");
                        }
                    }
                    Err(error) => said += &format!("\nFiles unavailable: {}", error.message),
                }
            }
            words.push(said);
        }
        print(args, whole, words.join("\n\n"))
    }

    async fn show(&self, id: &str) -> Result<Ask, Error> {
        self.call(&AskShow {
            desk: self.desk.clone(),
            id: id.to_owned(),
        })
        .await
    }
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

async fn serve_here(words: &[String]) -> Result<(), Failed> {
    let instance = match words {
        [] => Instance::find(DESK, None)?,
        [dev] if dev == "--dev" => Instance::dev(DESK, Path::new(".desk-dev"))?,
        [dev, folder] if dev == "--dev" => Instance::dev(DESK, Path::new(folder))?,
        [named] if !named.starts_with('-') => Instance::find(DESK, Some(named))?,
        _ => {
            return Err(Failed::usage(
                "usage: desk serve [NAME|FILE|--dev [FOLDER]]",
            ));
        }
    };
    let server =
        (serve(&instance, &[LISTING]).await).map_err(|error| Failed::said(format!("{error:#}")))?;
    if words.first().is_some_and(|word| word == "--dev") {
        println!(
            "A development desk. In the shell where you use it, run:\n{}",
            instance.pointer()
        );
    }
    stopped().await;
    (server.stop().await).map_err(|error| Failed::said(format!("{error:#}")))
}

async fn backup(args: Args) -> Result<(), Failed> {
    let instance = Instance::find(DESK, None)?;
    let folder = match args.named().first() {
        // Another machine's folder is as it is given.
        Some(folder) if instance.here().is_ok() => {
            let folder = std::path::absolute(folder).map_err(Failed::said)?;
            Some(folder.to_string_lossy().into_owned())
        }
        folder => folder.cloned(),
    };
    let made = instance.call(&DeskBackup { folder }).await?;
    let words = format!(
        "Backed up to {}: the records, and {} files, {} of them new.",
        made.folder, made.files, made.copied
    );
    print(&args, &made, words)?;
    all_there(&made.lacks)
}

fn restore(args: &Args) -> Result<(), Failed> {
    let folder = Path::new(&args.named()[0]);
    let backed = Backed::open(folder)?;
    let is_set = std::env::var("AHJO_DESK").is_ok_and(|named| !named.is_empty());
    let named = match args.named().get(1) {
        Some(named) => Some(named.as_str()),
        None if is_set => None,
        None => Some(&*backed.instance),
    };
    let instance = Instance::find(DESK, named).map_err(|error| match &*error.code {
        "no_instance" => Failed::said(format!(
            "{}: set it up with ahjo install desk, stop it, and restore then",
            error.message
        )),
        _ => error.into(),
    })?;
    let data = &instance.here()?.data;
    let file = instance.config.file();
    let settings = std::fs::read_to_string(file).map_err(Failed::said)?;
    let held = instance.hold()?;
    let lacks = backed.restore(folder, data)?;
    drop(held);
    let mut words = format!(
        "The desk of {} is restored in {}.",
        backed.at,
        data.display()
    );
    if settings != backed.settings {
        words += &format!(
            "\nIts settings were others than {} has. They are in {}: copy its [desk] sections, \
             or the desks in them are not shown.",
            file.display(),
            data.join(Backed::SETTINGS).display()
        );
    }
    words += "\nIts connection to a brain is not in a backup. Start it as before.";
    let lacks: Vec<NotBackedUp> = (lacks.into_iter())
        .map(|lack| NotBackedUp {
            ask: lack.ask,
            name: lack.name,
            why: lack.why,
        })
        .collect();
    // `ahjo install desk --backup` reads this.
    let restored = serde_json::json!({
        "at": backed.at,
        "settings": backed.settings,
        "lacks": lacks,
    });
    print(args, &restored, words)?;
    all_there(&lacks)
}

/// The records on this machine that `args` mean, while no server has them.
fn records(args: &Args) -> Result<(Held, Records), Failed> {
    let instance = Instance::find(DESK, None)?;
    let data = &instance.here()?.data;
    let held = instance.hold()?;
    let records = Records::open(&instance.config, data, named(args).as_deref())?;
    Ok((held, records))
}

async fn import(args: &Args) -> Result<(), Failed> {
    let folder = Path::new(&args.named()[0]);
    let (_held, records) = records(args)?;
    let desk = records.desk().to_owned();
    let Some(mut old) = records.read_old(folder)? else {
        println!(
            "The desk {desk} holds all of {} already: nothing was added.",
            folder.display()
        );
        return Ok(());
    };
    let (mut files, mut lacks) = (media::Files::default(), Vec::new());
    let mut alone = Vec::new();
    // Many rounds show the same file. Beside it, why a page came alone.
    type Read = Result<(DraftMedia, Option<String>), String>;
    let mut known: HashMap<(String, Option<String>), Read> = HashMap::new();
    for (ask, media) in old.media_mut() {
        let which = (media.path.clone(), media.root.clone());
        if !known.contains_key(&which) {
            let mut draft = DraftMedia {
                path: Some(media.path.clone()),
                root: media.root.clone(),
                ..DraftMedia::default()
            };
            let added = files.add(&mut draft).await;
            let added = match added {
                Ok(()) => Ok((draft, None)),
                Err(error) => {
                    let why = error.why().to_owned();
                    draft.files.clear();
                    match files.add_alone(&mut draft) {
                        Ok(true) => Ok((draft, Some(why))),
                        _ => Err(why),
                    }
                }
            };
            known.insert(which.clone(), added);
        }
        match &known[&which] {
            Ok((draft, why)) => {
                media.files.clone_from(&draft.files);
                media.unconverted.clone_from(&draft.unconverted);
                alone.extend(why.iter().map(|why| format!("{ask} {}: {why}", media.id)));
            }
            Err(why) => lacks.push(format!("{ask} {}: {why}", media.id)),
        }
    }
    files.keep(&records.copies)?;
    let came = records.import(old)?;
    println!(
        "The desk {desk} holds the {} asks of {}, in {} rounds. {} updates that waited for a Bead \
         or the brain are made when its server runs: do not start the other one again.",
        came.asks,
        folder.display(),
        came.rounds,
        came.waiting
    );
    if !came.unknown.is_empty() {
        let fields = came.unknown.iter();
        let fields: Vec<String> = fields
            .map(|(name, count)| format!("{name} ({count})"))
            .collect();
        println!(
            "Kept for desk export --state, and shown nowhere: {}",
            fields.join(", ")
        );
    }
    let answered = came.lacks.iter();
    lacks.extend(answered.map(|it| format!("{} {}: {}", it.ask, it.name, it.why)));
    say("Not there, so the asks say they are missing:", &lacks);
    say(
        "Brought without the other files of their folders, which they may use:",
        &alone,
    );
    Ok(())
}

fn export_state(args: &Args) -> Result<(), Failed> {
    let folder = args.value("--state").unwrap_or_default();
    let (_held, records) = records(args)?;
    let left_out = records.export(Path::new(folder))?;
    println!(
        "The desk {} is in {folder} as the program before keeps one, with the updates that still \
         wait: do not start this server again while that one runs.",
        records.desk()
    );
    say("Left out, and still in this desk:", &left_out);
    Ok(())
}

/// Prints `lines` under what they are, if there are any.
fn say(what: &str, lines: &[String]) {
    if !lines.is_empty() {
        println!("{what}\n{}", lines.join("\n"));
    }
}

/// Fails naming the files a backup lacks, if any.
fn all_there(lacks: &[NotBackedUp]) -> Result<(), Failed> {
    if lacks.is_empty() {
        return Ok(());
    }
    let lines: Vec<String> = (lacks.iter())
        .map(|lack| format!("{} {}: {}", lack.ask, lack.name, lack.why))
        .collect();
    let count = match lacks.len() {
        1 => "1 file is".into(),
        count => format!("{count} files are"),
    };
    Err(Failed::said(format!(
        "{count} not in the backup:\n{}",
        lines.join("\n")
    )))
}

async fn ask(args: Args) -> Result<(), Failed> {
    let mut request = draft::read(&args)?;
    if request.ask.session.is_none() {
        (request.ask.session, request.ask.tmux) = session::here();
    }
    let server = Server::of(&args).await?;
    request.desk = server.desk.clone();
    let posting = async {
        let files = media::Files::of(&mut request.ask).await?;
        if !args.has("--no-review") {
            checked(&server, &request).await?;
        }
        files.send(&server).await?;
        Ok::<_, Failed>(server.call(&request).await?)
    };
    // An agent that checks the ask is in a group of its own: it is not told
    // to end with this command, so this one ends it.
    let posted = tokio::select! {
        posted = posting => posted?,
        () = stopped() => {
            return Err(Failed::said("stopped; desk list says whether the ask was posted"));
        }
    };
    let mut words = format!("{} {}", posted.ask.id, posted.url);
    if let Some(session) = &posted.ask.now.posted.session {
        let how = match &posted.ask.now.posted.tmux {
            Some(tmux) => format!("{}, followed if renamed", tmux.id),
            None => "by name only".into(),
        };
        words.push_str(&format!(
            "\nTied to tmux session {session} ({how}): the Desk app tells it when {} answers.",
            server.user
        ));
    }
    if !posted.still_open.is_empty() {
        words.push_str(&format!(
            "\nKept from chats from now on. What was answered before is not taken back: they \
             may still read {}.",
            posted.still_open.join(", ")
        ));
    }
    for media in posted.ask.now.posted.all_media() {
        if let Some(why) = &media.unconverted {
            words.push_str(&format!(
                "\n{} is kept as posted, and may not play everywhere: {why}",
                media.id
            ));
        }
    }
    print(&args, &posted.ask, words)
}

/// Stops an ask that the desk's check has something to say about. It never
/// posts one that could not be checked: the one who asks decides.
async fn checked(server: &Server, request: &AskCreate) -> Result<(), Failed> {
    let asked = AskCheck {
        desk: request.desk.clone(),
        round_of: request.round_of.clone(),
        ask: request.ask.clone(),
    };
    let checks = match server.call(&asked).await {
        Ok(checks) => checks,
        // A server from before there was a check.
        Err(error) if error.code == "unknown_command" => return Ok(()),
        Err(error) if error.code == "no_check" => return Err(unchecked(&error.message)),
        Err(error) => return Err(error.into()),
    };
    let user = &server.user;
    let wording = async {
        match &checks.wording {
            Some(reader) => check::wording(reader, &request.ask, user).await,
            None => Ok(None),
        }
    };
    let sources = async {
        match &checks.sources {
            Some(reader) => check::sources(reader, &request.ask, user).await,
            None => Ok(None),
        }
    };
    let (wording, sources) = tokio::join!(wording, sources);
    let (mut found, mut failed) = (Vec::new(), Vec::new());
    for read in [wording, sources] {
        match read {
            Ok(told) => found.extend(told),
            // Both fail alike when the agent is signed out.
            Err(why) if failed.contains(&why) => {}
            Err(why) => failed.push(why),
        }
    }
    let left_out: Vec<String> = [&checks.wording, &checks.sources]
        .into_iter()
        .flatten()
        .flat_map(|reader| reader.left_out.clone())
        .collect();
    if !left_out.is_empty() {
        eprintln!(
            "desk: too long to check the ask against with the rest: {}",
            left_out.join(", ")
        );
    }
    if !failed.is_empty() {
        found.push(unchecked(&failed.join("; ")).message);
    } else if !found.is_empty() {
        found.insert(
            0,
            "desk: the check before posting found something; nothing was posted.".into(),
        );
        found.push(
            "Change what holds, then post the same command with --no-review. There is no second \
             check."
                .into(),
        );
    }
    match found.is_empty() {
        true => Ok(()),
        false => Err(Failed {
            message: found.join("\n"),
            code: 1,
        }),
    }
}

fn unchecked(why: &str) -> Failed {
    Failed::said(format!(
        "the ask could not be checked: {why}. Nothing was posted; the same command with \
         --no-review posts it unchecked."
    ))
}

async fn answer(args: Args) -> Result<(), Failed> {
    let options: Vec<String> = args.values("--pick").map(str::to_owned).collect();
    let verdict = match args.value("--verdict") {
        Some(_) if !options.is_empty() => {
            return Err(Failed::usage("--pick is the verdict: leave --verdict out"));
        }
        None if !options.is_empty() => Verdict::Pick,
        Some("accept") => Verdict::Accept,
        Some("send back") => Verdict::SendBack,
        Some("acknowledge") => Verdict::Acknowledge,
        Some("reject") => Verdict::Reject,
        Some("elsewhere") => Verdict::Elsewhere,
        Some("close work") => Verdict::CloseWork,
        None if args.value("--comment").is_some() => Verdict::Marks,
        _ => {
            return Err(Failed::usage(
                "--verdict is accept, send back, acknowledge, reject, elsewhere or close work; \
                 else --pick an option, or --comment alone",
            ));
        }
    };
    let server = Server::of(&args).await?;
    let id = id(&args).to_owned();
    let round = match args.number("--round")? {
        Some(round) => round,
        None => server.show(&id).await?.now.round,
    };
    let answered = server
        .call(&AskAnswer {
            desk: server.desk.clone(),
            id,
            round,
            revision: None,
            verdict,
            options,
            comment: args.value("--comment").unwrap_or_default().to_owned(),
            answers: std::collections::BTreeMap::new(),
            attachments: Vec::new(),
            via: Some("the command line".into()),
        })
        .await?;
    let words = answered.line().to_string();
    print(&args, &answered, words)
}

async fn show(args: Args) -> Result<(), Failed> {
    if args.has("--all-rounds") && args.value("--round").is_some() {
        return Err(Failed::usage(
            "--round names one round, --all-rounds is all",
        ));
    }
    let server = Server::of(&args).await?;
    let ask = server.show(id(&args)).await?;
    match args.number("--round")? {
        Some(number) => {
            let round = (ask.round(number))
                .ok_or_else(|| Failed::said(format!("{} has no round {number}", ask.id)))?;
            // The whole ask as it was then, with its id and Bead.
            let then = Ask {
                now: round.clone(),
                history: (ask.history.iter())
                    .filter(|old| old.round < number)
                    .cloned()
                    .collect(),
                ..ask.clone()
            };
            server.print(&args, &ask, &then, &[round]).await
        }
        None if args.has("--all-rounds") => {
            let rounds: Vec<&Round> = ask.rounds().collect();
            server.print(&args, &ask, &ask, &rounds).await
        }
        None => server.print(&args, &ask, &ask, &[&ask.now]).await,
    }
}

async fn wait(args: Args) -> Result<(), Failed> {
    let timeout = match args.value("--timeout") {
        None => None,
        Some(given) => Some(
            (given.parse().ok())
                .and_then(|seconds: f64| Duration::try_from_secs_f64(seconds.max(0.)).ok())
                .ok_or_else(|| Failed::usage(format!("--timeout is seconds, not {given}")))?,
        ),
    };
    let (server, id) = (Server::of(&args).await?, id(&args));
    // A server that is not there at the start, or an ask that is not, is
    // told at once; one that goes away later is waited for.
    server.show(id).await?;
    let Some(ask) = watch(&server, id, timeout, false).await? else {
        return Err(Failed {
            message: format!("{id}: timed out waiting for an answer"),
            code: 2,
        });
    };
    if ask.now.answer.is_some() {
        return server.print(&args, &ask, &ask, &[&ask.now]).await;
    }
    Err(Failed::said(match ask.now.status {
        Status::Dropped => format!(
            "{id} was dropped by {} without an answer; tidy it up and end it with close or \
             withdraw",
            server.user
        ),
        status => format!("{id} was {} without an answer", status.word()),
    }))
}

/// The ask once it is answered or over, or once its check has ended
/// (`checked`); `None` when the time runs out first.
async fn watch(
    server: &Server,
    id: &str,
    timeout: Option<Duration>,
    checked: bool,
) -> Result<Option<Ask>, Failed> {
    let started = Instant::now();
    let mut away: Option<Instant> = None;
    loop {
        let left = timeout.map(|timeout| timeout.saturating_sub(started.elapsed()));
        let request = AskWait {
            desk: server.desk.clone(),
            id: id.to_owned(),
            seconds: left.map(|left| left.min(LONGEST_WAIT).as_secs_f64()),
            checked,
        };
        match server.call(&request).await {
            Ok(ask) => {
                away = None;
                let is_over = match checked {
                    true => ask.now.check.as_ref().is_none_or(|check| !check.running),
                    false => ask.now.status != Status::Open || ask.now.answer.is_some(),
                };
                if is_over {
                    return Ok(Some(ask));
                }
            }
            Err(error) => {
                let is_away = ["no_server", "timeout"].contains(&error.code.as_str())
                    && away.get_or_insert_with(Instant::now).elapsed() < AWAY;
                if !is_away {
                    return Err(error.into());
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        if timeout.is_some_and(|timeout| started.elapsed() >= timeout) {
            return Ok(None);
        }
    }
}

/// The user's Done from here. Says what the check found either way.
async fn done(args: Args) -> Result<(), Failed> {
    let (server, id) = (Server::of(&args).await?, id(&args));
    let round = server.show(id).await?.now.round;
    let done = AskDone {
        desk: server.desk.clone(),
        id: id.to_owned(),
        round,
        comment: String::new(),
        via: Some("the command line".into()),
    };
    server.call(&done).await?;
    let watched = watch(&server, id, None, true).await?;
    let ask = watched.expect("only a time limit ends it without one");
    server.print(&args, &ask, &ask, &[&ask.now]).await
}

async fn search(args: Args) -> Result<(), Failed> {
    let request = AskSearch {
        desk: args.value("--project").map(str::to_owned),
        words: args.named().join(" "),
        limit: None,
    };
    let found = Instance::find(DESK, None)?.call(&request).await?;
    let mut words: Vec<String> = (found.asks.iter())
        .map(|found| format!("{}\n  {}", found.ask, found.text))
        .collect();
    match found.total - found.asks.len() {
        0 if found.total == 0 => words.push("No ask holds all these words.".into()),
        0 => {}
        more => words.push(format!(
            "{more} more: search with another word to narrow it"
        )),
    }
    print(&args, &found, words.join("\n"))
}

async fn export(args: Args) -> Result<(), Failed> {
    let since = args.value("--since").map(moment).transpose()?;
    let server = Server::of(&args).await?;
    let list = AskList {
        desk: server.desk.clone(),
        status: args.has("--open").then_some(Status::Open),
        ..AskList::default()
    };
    let mut asks = server.call(&list).await?.asks;
    let wanted = args.named();
    let unknown: Vec<&str> = (wanted.iter())
        .filter(|id| !asks.iter().any(|ask| ask.id == **id))
        .map(String::as_str)
        .collect();
    if !unknown.is_empty() {
        let which = if args.has("--open") {
            "Not open"
        } else {
            "Unknown"
        };
        let unknown = unknown.join(", ");
        return Err(Failed::said(format!("{which} asks: {unknown}")));
    }
    asks.retain(|ask| wanted.is_empty() || wanted.contains(&ask.id));
    if let Some(since) = since {
        asks.retain(|ask| (ask.updated_at.parse()).is_ok_and(|at: Timestamp| at >= since));
    }
    let mut whole = Vec::new();
    for ask in &asks {
        whole.push(server.show(&ask.id).await?);
    }
    let words: Vec<String> = (whole.iter())
        .map(|ask| format!("## {}\n", ask.text(&ask.now)))
        .collect();
    print(&args, &whole, words.join("\n"))
}

/// A moment given as a date, or a date and time: in UTC unless it says.
fn moment(given: &str) -> Result<Timestamp, Failed> {
    let in_utc = || {
        let given: jiff::civil::DateTime = given.parse().ok()?;
        Some(given.to_zoned(jiff::tz::TimeZone::UTC).ok()?.timestamp())
    };
    (given.parse().ok()).or_else(in_utc).ok_or_else(|| {
        Failed::usage(format!(
            "--since is a time such as 2026-01-31 or 2026-01-31T09:00Z, not {given}"
        ))
    })
}

async fn list(args: Args) -> Result<(), Failed> {
    if let Some(kind) = args.value("--kind")
        && !KINDS.contains(&kind)
    {
        let kinds = KINDS.join(", ");
        return Err(Failed::usage(format!("--kind is one of {kinds}")));
    }
    let server = Server::of(&args).await?;
    let listed = server
        .call(&AskList {
            desk: server.desk.clone(),
            status: match (args.has("--open"), args.has("--dropped")) {
                (true, true) => return Err(Failed::usage("--open or --dropped, not both")),
                (true, false) => Some(Status::Open),
                (false, true) => Some(Status::Dropped),
                (false, false) => None,
            },
            bead: (args.value("--bead"))
                .filter(|bead| !bead.is_empty())
                .map(str::to_owned),
            kind: args.value("--kind").map(str::to_owned),
        })
        .await?;
    for it in &listed.parked {
        eprintln!("desk: not delivered, and no longer tried: {it}");
    }
    if !listed.parked.is_empty() {
        eprintln!("desk: desk sync tries again; desk sync --drop ID gives one up");
    }
    print(&args, &listed.asks, lines(&listed.asks))
}

async fn sync(args: Args) -> Result<(), Failed> {
    let ids = args.named().to_vec();
    if args.has("--drop") && ids.is_empty() {
        return Err(Failed::usage("name the asks to give up, such as Q1"));
    }
    let server = Server::of(&args).await?;
    let desk = server.desk.clone();
    if args.has("--drop") {
        let given_up = server.call(&DeliveryDrop { desk, ids }).await?;
        let words = format!("{} given up.", deliveries(given_up.dropped));
        return print(&args, &given_up, words);
    }
    let tried = server.call(&DeliveryRetry { desk, ids }).await?;
    arrived(
        &args,
        &tried,
        "Everything is delivered.".into(),
        &tried.left,
    )
}

async fn record(args: Args) -> Result<(), Failed> {
    let ids = args.named().to_vec();
    if ids.is_empty() != args.has("--answered") {
        return Err(Failed::usage("name asks, or --answered for all of them"));
    }
    let server = Server::of(&args).await?;
    let desk = server.desk.clone();
    let written = server.call(&PageRewrite { desk, ids }).await?;
    let pages = match written.ids.len() {
        1 => "1 brain page is".to_owned(),
        count => format!("{count} brain pages are"),
    };
    let words = format!("{pages} written or unchanged.");
    arrived(&args, &written, words, &written.left)
}

fn deliveries(count: usize) -> String {
    match count {
        1 => "1 delivery".into(),
        _ => format!("{count} deliveries"),
    }
}

/// Prints `words` when nothing is `left`, else what is, as a failure.
fn arrived(
    args: &Args,
    answer: &impl Serialize,
    words: String,
    left: &[Undelivered],
) -> Result<(), Failed> {
    if args.has("--json") || left.is_empty() {
        print(args, answer, words)?;
    }
    if left.is_empty() {
        return Ok(());
    }
    let lines: Vec<String> = left.iter().map(Undelivered::to_string).collect();
    let (count, lines) = (deliveries(left.len()), lines.join("\n"));
    Err(Failed::said(format!("{count} not made:\n{lines}")))
}

/// One line for each ask.
fn lines(asks: &[AskLine]) -> String {
    let lines: Vec<String> = asks.iter().map(AskLine::to_string).collect();
    lines.join("\n")
}

async fn inbox(args: Args) -> Result<(), Failed> {
    let server = Server::of(&args).await?;
    let desk = server.desk.clone();
    if args.has("--all") {
        let open = AskList {
            desk,
            status: Some(Status::Open),
            ..AskList::default()
        };
        let mut asks = server.call(&open).await?.asks;
        asks.sort_by_key(|ask| ask.revision);
        return print(&args, &asks, lines(&asks));
    }
    let set = std::env::var("DESK_READER").ok();
    let reader = args.value("--as").or(set.as_deref()).unwrap_or("lead");
    let reader = reader.to_owned();
    let list = InboxList {
        desk: desk.clone(),
        reader: reader.clone(),
    };
    let found = server.call(&list).await?;
    print(&args, &found.asks, lines(&found.asks))?;
    // Only now: what did not get this far is listed again.
    let upto = found.upto;
    server.call(&InboxMarkSeen { desk, reader, upto }).await?;
    Ok(())
}

/// An agent's comment, under the name of the session it runs in unless it
/// gives another.
async fn reply(args: Args) -> Result<(), Failed> {
    let (session, _) = session::here();
    let given = args.value("--author").map(str::trim);
    let author = (given.filter(|name| !name.is_empty()))
        .or(session.as_deref())
        .unwrap_or("agent")
        .to_owned();
    let server = Server::of(&args).await?;
    // Every agent of the user's runs under their login name.
    let login = std::env::var("USER").unwrap_or_default().to_lowercase();
    if [server.user.to_lowercase(), login].contains(&author.to_lowercase()) {
        return Err(Failed::said(format!(
            "desk reply speaks for an agent, not as {author}: the words of {} come from the desk",
            server.user
        )));
    }
    let request = AskComment {
        desk: server.desk.clone(),
        id: id(&args).to_owned(),
        round: None,
        text: args.named()[1].clone(),
        author: Some(author),
        session,
    };
    let said = server.call(&request).await?;
    print(&args, &said, said.line().to_string())
}

async fn take(args: Args) -> Result<(), Failed> {
    let (session, tmux) = match args.value("--session") {
        Some(named) => (Some(named.to_owned()), None),
        None => session::here(),
    };
    let session = session.ok_or_else(|| {
        Failed::said(
            "take runs inside the tmux session that takes the asks, or names one with --session",
        )
    })?;
    let server = Server::of(&args).await?;
    let request = AskTake {
        desk: server.desk.clone(),
        ids: args.named().to_vec(),
        session: session.clone(),
        tmux,
    };
    let taken = server.call(&request).await?;
    let told = format!("the Desk app tells it when {} answers.", server.user);
    let words: Vec<String> = (taken.asks.iter())
        .map(|ask| format!("{} is tied to tmux session {session}: {told}", ask.id))
        .collect();
    print(&args, &taken.asks, words.join("\n"))
}

async fn end(args: Args, how: End) -> Result<(), Failed> {
    let server = Server::of(&args).await?;
    let ended = server
        .call(&AskEnd {
            desk: server.desk.clone(),
            id: id(&args).to_owned(),
            how,
            round: None,
            comment: String::new(),
        })
        .await?;
    let words = ended.line().to_string();
    print(&args, &ended, words)
}
