//! `ahjo host run`, `change`, `room`, `reserve`, `create`, `close` and `repair`: the binary's own verbs,
//! which ask no node. What they go by is in the state folder they
//! are given; without one they refuse, since heavy and gpu-lock know who gives
//! out this machine's room.
//!
//! What is wrong with a command line is said with exit code 2, before
//! anything else is looked at.

use std::ffi::{OsStr, OsString};
use std::io::Write as _;
use std::os::fd::AsFd as _;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use ahjo_admission as engine;
use ahjo_admission::{CardNeed, Class};
use ahjo_host_contract::claims::{self, AskingSession, GpuNeed};
use ahjo_host_contract::record::{Measured, UserRef};
use ahjo_node_kit::private::PrivateList;
use serde::Deserialize;

use super::open::SETTINGS;
use super::scope::COULD_NOT_START;
use super::signals::can_write;
use super::starter::{LEDGER_UNREADABLE, NO_ROOM};
use super::{
    Admission, Ages, Ask, Asker, CLAIM_VARIABLE, Change, Error, Exit, Job, Outcome, Program,
    Programs, Reader, STATE_VARIABLE, Sccache, Signals, Starter, SystemdRun, gate, is_of_windows,
    own_group, program, words,
};
use crate::host::processes::private;
use crate::meter::{HOST_SLICE, machine};

/// A starter starts itself again as this, in the job's scope.
const GATE: &str = "gate";

const RUN_USAGE: &str =
    "usage: ahjo host run [--memory GiB] [--hold GiB] [options] -- command [args]";
const CHANGE_USAGE: &str = "usage: ahjo host change [--hold GiB] [--card GiB] [--wait]";
const CREATE_USAGE: &str = "usage: ahjo host create --state folder [--settings file]";
const CLOSE_USAGE: &str = "usage: ahjo host close --state folder";
const ROOM_USAGE: &str = "usage: ahjo host room --state folder";
const RESERVE_USAGE: &str = "usage: ahjo host reserve --state folder (--card GiB|whole | --none)";

const REPAIR_USAGE: &str = "usage: ahjo host repair --state folder";

const RUN_HELP: &str = "
Wait until this machine has room for a command, run it, and say at the end
what it held. It runs in a systemd scope of its own, and its room is kept
until every process of it has ended. A command run inside such a job uses
that job's room. Files, sockets and pipes the caller left open for it reach
the command, as when a shell starts it, so a lock held through one stays held
until the job lets go of it. Outside of such a job it refuses without --state.
Use heavy run, or run_gpu_job.sh for the graphics card: they know who gives
out this machine's room, and ask Host where it does.

  --memory          GiB: the most memory it may use, enforced. What is
                    reserved is what such jobs held before, or else all of
                    it, as for every job that a shell runs, or a
                    launcher such as taskset
  --hold            GiB: reserve this much instead; alone, it is the most too
  --windows-memory  GiB: what it needs of Windows' memory. For a command that
                    is a Windows program (.exe) it is --memory, or --hold,
                    where this is not given, and 8 with none of them. Give it
                    for a script that starts one
  --card            whole, or GiB: what it needs of the graphics card
                    A signal sent to ahjo then goes to all of the job
  --all-cores       it uses every core for minutes
  --class           user, agent or can-wait: whose work it is, first served
                    first (default agent); an agent's job is never user
  --kind            what kind of work it is, for the record: letters a to z,
                    digits and ._:- , at most 64
  --state           folder: the state folder to ask in

Without --memory and --hold a job nobody knows reserves all of the memory
for jobs. Exit codes: the command's own; 75 there is no room for it, 69 the
state cannot be read, 125 the command could not be started, 2 the command
line was wrong.";

const CHANGE_HELP: &str = "
Change the room of the job this runs in, which ahjo host run started: a
service that is to load a model asks for more first, and gives it back after.
Each figure is what the job is to have from now on, not what is added; what
is not named stays.

  --hold  GiB: the memory to reserve, at most what the job may use (the
          --memory it was started with)
  --card  GiB: what it needs of the graphics card; 0 gives it back
  --wait  wait until there is room for more; without it, no room now is 75

Less is given back at once: let go of it first, of the graphics card's memory
as of the rest, since others are given it from then on. More is asked for like
a new request of the job's class, and the job keeps what it has until then.
Less of one and more of the other is one change, and gives nothing back until
the rest fits: to give back at once, ask in two.

More is refused at once, with --wait too, where it would not fit with every
other job ended, or where it would wait for a job that waits for more itself.
One that waits can still be refused, when programs that are not Host's jobs
take the memory it waits for. One change is made at a time, and one whose ahjo
host change has ended is dropped.

Start such a job with --hold: without it, what is reserved at the start is
what such jobs held at their most. Exit codes: 0 the job has it; 75 there is
no room for it, and the job keeps what it had; 69 this runs in no job of
Host's, or the state cannot be read; 125 it could not begin to ask, and
nothing was changed; 2 the command line was wrong.";

/// Said as a state folder is made ready: a job's own output is no place for it.
const NO_PRIVATE_LIST: &str = "the settings name no private_workspaces, so every \
job is recorded with its folder's path. If this machine has private workspaces, \
name their list there, as [host] in the node's config does";

const CREATE_HELP: &str = "
Make the ledger of a state folder in which no job has room yet. It is not
made over one that is there, or while a job runs in the folder's slice.

  --settings  file: put it in the folder as settings.toml once the ledger is
              there. A folder without that file gives out no room, so nobody
              meets one without the other. Refused where there is one
  --state  folder: it has a settings.toml, which says at least
             slice = \"user.slice/.../hostjobs.slice\"
                                  the jobs' slice, as a path below the cgroup
                                  root. The meter knows no other name
             pool_gib = 16        what all jobs may hold
           and may say windows, card and hand_back (the programs that tell of
           Windows' memory and the graphics card, and the command that gives
           WSL's file cache back; what is not named is taken not to be there),
           swap_gib, wsl_floor_gib, windows_floor_gib, card_headroom_gib,
           all_core_jobs, windows_ramp_s, front_after_s, repeated_within_s,
           repeat_every_s, look_every_s, sample_every_s, starts_within_s, and
           private_workspaces (the list of private workspaces, as [host] in the
           node's config names it: a job in one is recorded without its folder)";

const CLOSE_HELP: &str = "
End what ahjo host create began: the ledger and then settings.toml get another
name beside where they are, and from then on the folder gives out no room. The
record stays.

It is refused, and nothing is changed, while a job has room or runs in the
folder's slice, a request waits, the end of a job is not in the record yet, or
the user keeps the graphics card.

  --state  folder: the state folder, with its settings.toml

Exit codes: 0 it is closed; 1 it is not; 2 the command line was wrong.";

const ROOM_HELP: &str = "
Say which jobs have room and which wait for it, and why.

  --state  folder: the state folder, with its settings.toml

Exit codes: 0; 69 the state cannot be read; 2 the command line was wrong.";

const RESERVE_HELP: &str = "
Keep the graphics card, or some of its memory, for the user, such as for a
game. Jobs that have some of it run on, and no other is given what is kept. It
stays until it is given back, also when the machine starts again.

  --card   GiB, or whole: what the user keeps from now on, in the place of what
           they kept before
  --none   give it back
  --state  folder: the state folder, with its settings.toml

Exit codes: 0 it is kept, or given back; 69 the state cannot be read; 125 it
could not be done; 2 the command line was wrong.";

const REPAIR_HELP: &str = "
Make the ledger of a state folder again when it is broken or gone, with the
jobs that run in it. They go on and keep their room, as far as the folder's
claims.jsonl and the broken ledger tell it. A job of which claims.jsonl does
not tell, or may lack a change, has the most it may have: its memory limit or
else all of the memory for jobs, and what is left of the graphics card.

Such a job can say from inside that it needs less: ahjo host change --hold.
If it has the whole graphics card, it gives that back with --card 0 and then
asks for the part it needs. Where Windows' memory counts, nobody is given room
beside a job of which claims.jsonl does not tell for the first 3 minutes
(windows_ramp_s in settings.toml).

The broken ledger is kept beside the new one. Lost are the requests that
waited and the jobs that had room but had not begun: each ends with exit code
69 or 125, and has to be started again.

It changes nothing where the ledger can be read, is of another version or is
kept from it by the disk, or where it cannot see which jobs run. A ledger
whose version number is damaged counts as one of another version: move
ledger.json away by hand first.

  --state  folder: the state folder, with its settings.toml

Exit codes: 0 the ledger is made again; 1 nothing was changed, or not all of
it was done and it can be asked again; 2 the command line was wrong.";

const NO_STATE: &str = "Without --state it is not known whose room to ask for: use heavy run, or \
                        run_gpu_job.sh for the graphics card";

const IN_NO_JOB: &str = "This runs in no job that ahjo host run started, and only such a job has room \
                         to change";

const GIB: f64 = (1_u64 << 30) as f64;
/// In GiB; more than any machine has.
const MOST_GIB: f64 = (1_u64 << 20) as f64;
/// In seconds; a year.
const MOST_SECONDS: f64 = 366. * 86_400.;

/// For how long Windows or the card fails before its errors are the answer.
const FAILS_AFTER: Duration = Duration::from_secs(60);

/// A request that waits for Windows' memory, or behind another one, asks
/// Windows no more often.
const WINDOWS_RECENT_FOR: Duration = Duration::from_secs(15);
const PROGRAM_WITHIN: Duration = Duration::from_secs(20);
/// The meter asks the journal how a job ended before it tells.
const METER_TELLS_WITHIN: Duration = Duration::from_secs(30);

/// Runs one of these verbs, given what came after it, and returns the exit
/// code to end with; none when `verb` is not one of them. A process that
/// starts a job must have done nothing in a second thread before.
pub fn run(verb: &OsStr, args: Vec<OsString>) -> Option<i32> {
    let options = args.iter().take_while(|arg| *arg != "--");
    let asks_help = options
        .into_iter()
        .any(|arg| arg == "--help" || arg == "-h");
    let verb = verb.to_str()?;
    Some(match verb {
        "run" if asks_help => print(RUN_USAGE, RUN_HELP),
        "change" if asks_help => print(CHANGE_USAGE, CHANGE_HELP),
        "create" if asks_help => print(CREATE_USAGE, CREATE_HELP),
        "close" if asks_help => print(CLOSE_USAGE, CLOSE_HELP),
        "room" if asks_help => print(ROOM_USAGE, ROOM_HELP),
        "reserve" if asks_help => print(RESERVE_USAGE, RESERVE_HELP),
        "repair" if asks_help => print(REPAIR_USAGE, REPAIR_HELP),
        "run" => run_job(args),
        "change" => change(args),
        "create" => create(args),
        "close" => in_folder(args, CLOSE_USAGE, |admission| {
            admission.close().map(|aside| words::closed(&aside))
        }),
        "room" => room(args),
        "reserve" => reserve(args),
        "repair" => in_folder(args, REPAIR_USAGE, |admission| {
            admission
                .repair()
                .map(|repaired| words::repaired(&repaired))
        }),
        GATE => gate(args.into_iter()),
        _ => return None,
    })
}

fn print(usage: &str, help: &str) -> i32 {
    println!("{usage}{help}");
    0
}

/// A terminal or a pipe that has gone, or that nobody reads, is no reason to
/// leave a job alone.
fn tell(words: &str) {
    let mut stderr = std::io::stderr();
    // A pipe that can be written to takes this much at once.
    for part in format!("ahjo host: {words}\n").as_bytes().chunks(4096) {
        if !can_write(stderr.as_fd()) || stderr.write_all(part).is_err() {
            return;
        }
    }
}

fn ends(code: i32, why: &str) -> i32 {
    tell(why);
    code
}

/// Runs a verb that is given a state folder and nothing else, and says what it
/// came to.
fn in_folder(
    args: Vec<OsString>,
    usage: &str,
    verb: impl FnOnce(&Admission) -> Result<Vec<String>, Error>,
) -> i32 {
    let state = match state_and(args, |option, _| Err(no_option(&option))) {
        Ok(state) => state,
        Err(why) => return ends(2, &format!("{why}\n{usage}")),
    };
    let done = Settings::read(&state)
        .and_then(|settings| verb(&settings.admission).map_err(|error| error.to_string()));
    match done {
        Ok(said) => {
            said.iter().for_each(|words| tell(words));
            0
        }
        Err(why) => ends(1, &why),
    }
}

fn no_option(option: &Given) -> String {
    format!("{} is no option of it", option.name)
}

/// The state folder a command line names, and `other` for each option that is
/// not that.
fn state_and(
    args: Vec<OsString>,
    mut other: impl FnMut(Given, &mut Args<std::vec::IntoIter<OsString>>) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let mut state = None;
    let mut args = Args(args.into_iter());
    while let Some(option) = args.next_option() {
        let option = option?;
        match option.name.as_str() {
            "--state" => state = Some(args.value(option)?),
            _ => other(option, &mut args)?,
        }
    }
    let state = state.filter(|state| !state.is_empty());
    let state = state.ok_or("Say which folder with --state")?;
    Ok(state.into())
}

fn create(args: Vec<OsString>) -> i32 {
    let mut from = None;
    let state = state_and(args, |option, args| match option.name.as_str() {
        "--settings" => args
            .value(option)
            .map(|file| from = Some(PathBuf::from(file))),
        _ => Err(no_option(&option)),
    });
    let state = match state {
        Ok(state) => state,
        Err(why) => return ends(2, &format!("{why}\n{CREATE_USAGE}")),
    };
    let file = from.clone().unwrap_or_else(|| state.join(SETTINGS));
    let done = Settings::read_from(&file, &state).and_then(|(settings, text)| {
        let made = match from {
            None => settings.admission.create(),
            Some(_) => settings.admission.open(&text),
        };
        made.map_err(|error| error.to_string())?;
        Ok(settings.private.list.is_some())
    });
    match done {
        Err(why) => ends(1, &why),
        Ok(true) => 0,
        Ok(false) => ends(0, NO_PRIVATE_LIST),
    }
}

fn room(args: Vec<OsString>) -> i32 {
    let state = match state_and(args, |option, _| Err(no_option(&option))) {
        Ok(state) => state,
        Err(why) => return ends(2, &format!("{why}\n{ROOM_USAGE}")),
    };
    let room = Settings::read(&state)
        .and_then(|settings| settings.admission.room().map_err(|error| error.to_string()));
    match room {
        Ok(said) => {
            // Whoever reads it may have read enough.
            let _ = writeln!(std::io::stdout(), "{}", said.join("\n"));
            0
        }
        Err(why) => ends(LEDGER_UNREADABLE, &why),
    }
}

fn reserve(args: Vec<OsString>) -> i32 {
    let mut keeps = None;
    let state = state_and(args, |option, args| {
        let card = match option.name.as_str() {
            "--none" if option.value.is_some() => return Err("--none takes no value".into()),
            "--none" => None,
            "--card" => {
                let value = args.value(option)?;
                let need = match value == "whole" {
                    true => CardNeed::Whole,
                    false => CardNeed::Memory(bytes(&value).ok_or_else(|| {
                        let value = value.display();
                        format!(
                            "--card {value} is not a size: write whole, or how many GiB, like 6"
                        )
                    })?),
                };
                Some(need)
            }
            _ => return Err(no_option(&option)),
        };
        match keeps.replace(card) {
            None => Ok(()),
            Some(_) => Err("Say what the user keeps once, with --card or --none".into()),
        }
    });
    let asked = state.and_then(|state| {
        let keeps = keeps.ok_or("Say what the user keeps, with --card or --none")?;
        Ok((state, keeps))
    });
    let (state, keeps) = match asked {
        Ok(asked) => asked,
        Err(why) => return ends(2, &format!("{why}\n{RESERVE_USAGE}")),
    };
    let admission = match Settings::read(&state) {
        Ok(settings) => settings.admission,
        Err(why) => return ends(LEDGER_UNREADABLE, &why),
    };
    let done = admission
        .reserve_card(keeps)
        .and_then(|()| admission.show());
    match (done, keeps) {
        (Err(error), _) => ends(error.exit_code(), &error.to_string()),
        (Ok(_), None) => ends(0, "The user keeps none of the graphics card"),
        (Ok(shown), Some(card)) => {
            let granted = shown.ledger.granted.iter();
            let jobs = granted.filter(|grant| grant.needs.card.is_some()).count();
            ends(0, &words::user_keeps(card, jobs))
        }
    }
}

/// What is told of an option for which the state folder names no program.
fn names_no(option: &str, setting: &str, state: &OsStr) -> String {
    format!(
        "{option} cannot be given: {} names no {setting}, the program that tells how much there is",
        Path::new(state).join(SETTINGS).display()
    )
}

fn change(args: Vec<OsString>) -> i32 {
    let wants = match WantsChanged::read(args) {
        Ok(wants) => wants,
        Err(why) => return ends(2, &format!("{why}\n{CHANGE_USAGE}")),
    };
    let state = std::env::var_os(STATE_VARIABLE).filter(|state| !state.is_empty());
    let Some(state) = state else {
        return ends(LEDGER_UNREADABLE, IN_NO_JOB);
    };
    let Settings {
        admission,
        programs,
        ..
    } = match Settings::read(Path::new(&state)) {
        Ok(settings) => settings,
        Err(why) => return ends(LEDGER_UNREADABLE, &why),
    };
    let own_group = own_group(&admission.proc);
    let around = own_group.as_deref().map(|own| admission.around(own));
    let grant = match around.transpose() {
        Ok(Some(Some(grant))) => grant,
        Ok(_) => return ends(LEDGER_UNREADABLE, IN_NO_JOB),
        Err(error) => return ends(error.exit_code(), &error.to_string()),
    };
    if wants.card.is_some_and(|card| card > 0) && programs.card.is_none() {
        return ends(NO_ROOM, &names_no("--card", "card", &state));
    }
    let signals = match Signals::take() {
        Ok(signals) => signals,
        Err(error) => return ends(COULD_NOT_START, &format!("Nothing was changed: {error}")),
    };
    let change = Change {
        claim: grant.claim,
        hold: wants.hold,
        card: wants.card,
    };
    let has = change.needs(&grant.needs);
    let reader = Reader::new(&admission, programs, Some(signals.as_fd()));
    let stop = Some(signals.as_fd());
    match signals.stoppable(|| admission.change_room(change, wants.waits, reader, stop)) {
        Ok(Outcome::Granted) => ends(0, &words::has_now(&has)),
        Ok(Outcome::NotYet(why)) => ends(NO_ROOM, &words::not_yet(&why)),
        Ok(Outcome::Refused(short, why)) => {
            ends(NO_ROOM, &words::no_change(&grant.needs, &short, why))
        }
        Ok(Outcome::CardFails(why)) => {
            let why =
                format!("This job keeps the room it has: the graphics card does not answer: {why}");
            ends(NO_ROOM, &why)
        }
        Ok(Outcome::Stopped) => {
            let signal = signals.next().map_or(libc::SIGTERM, |heard| heard.number);
            Exit::Signal(signal).leave()
        }
        Err(error) => ends(error.exit_code(), &error.to_string()),
    }
}

/// What `ahjo host change` asks for, in bytes.
struct WantsChanged {
    hold: Option<u64>,
    card: Option<u64>,
    waits: bool,
}

impl WantsChanged {
    fn read(args: Vec<OsString>) -> Result<WantsChanged, String> {
        let mut wants = WantsChanged {
            hold: None,
            card: None,
            waits: false,
        };
        let mut args = Args(args.into_iter());
        while let Some(option) = args.next_option() {
            let option = option?;
            match option.name.as_str() {
                "--hold" => wants.hold = Some(args.bytes(option)?),
                "--card" => {
                    let value = args.value(option)?;
                    let gib = value.to_str().and_then(|value| value.parse().ok());
                    let why = || {
                        format!(
                            "--card {} is not a size: write how many GiB, like 6 or 0.5, or 0 to \
                             give it back",
                            value.display()
                        )
                    };
                    wants.card = Some(gib.and_then(in_bytes).ok_or_else(why)?);
                }
                "--wait" => match option.value {
                    None => wants.waits = true,
                    Some(_) => return Err("--wait takes no value".into()),
                },
                name => return Err(format!("{name} is no option of it")),
            }
        }
        if wants.hold.is_none() && wants.card.is_none() {
            return Err("Say what the job is to have, with --hold or --card".into());
        }
        Ok(wants)
    }
}

fn run_job(args: Vec<OsString>) -> i32 {
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let wants = match Wants::read(args, is_an_agents(&var)) {
        Ok(wants) => wants,
        Err(why) => return ends(2, &format!("{why}\n{RUN_USAGE}")),
    };
    let is_named = wants.state.is_some();
    let Some(state) = wants.state.or_else(|| var(STATE_VARIABLE)) else {
        return ends(LEDGER_UNREADABLE, NO_STATE);
    };
    let settings = match Settings::read(Path::new(&state)) {
        Ok(settings) => settings,
        Err(why) => return ends(LEDGER_UNREADABLE, &why),
    };
    let own_group = own_group(&settings.admission.proc);
    if !is_named {
        // The variable is for what runs in the job. What it started outside
        // of that, in heavy's slice say, has it too, and none of the room.
        let around = own_group
            .as_deref()
            .map(|own| settings.admission.around(own));
        match around.transpose() {
            Ok(Some(Some(_))) => {}
            Ok(_) => return ends(LEDGER_UNREADABLE, NO_STATE),
            Err(error) => return ends(error.exit_code(), &error.to_string()),
        }
    }
    let (programs, declared) = (&settings.programs, &wants.declared);
    for (option, setting, lacks) in [
        (
            "--windows-memory",
            "windows",
            declared.windows_memory.is_some() && programs.windows.is_none(),
        ),
        (
            "--card",
            "card",
            declared.gpu.is_some() && programs.card.is_none(),
        ),
    ] {
        if lacks {
            return ends(NO_ROOM, &names_no(option, setting, &state));
        }
    }
    let program = program::name(&wants.command);
    if is_of_windows(&program) && programs.windows.is_none() {
        let of_it = format!("Windows' memory for {program}");
        return ends(NO_ROOM, &names_no(&of_it, "windows", &state));
    }
    let claim = match new_claim() {
        Ok(claim) => claim,
        Err(error) => {
            let why = format!("The job was not started: no id for it could be made: {error}");
            return ends(COULD_NOT_START, &why);
        }
    };
    let signals = match Signals::take() {
        Ok(signals) => signals,
        Err(error) => {
            return ends(
                COULD_NOT_START,
                &format!("The job was not started: {error}"),
            );
        }
    };
    let Settings {
        admission,
        swap,
        programs,
        appears_within,
        sample_every,
        private,
    } = settings;
    let asker = Asker {
        program: Measured::Value(program),
        user: user(),
        project_folder: project_folder(&private),
        session: session(&var),
        within: var(CLAIM_VARIABLE).and_then(token),
        kind: wants.kind,
        declared: wants.declared,
    };
    let (needs, from) = admission.needs(&asker);
    let job = Job {
        ask: Ask {
            claim,
            class: wants.class,
            needs,
            from: Some(from),
            unit: None,
            asker,
        },
        command: wants.command,
        own_group,
    };
    // This very program, though another has been put in its place since.
    let own = format!("/proc/{}/exe", std::process::id());
    let starter = Starter {
        admission,
        scopes: SystemdRun { swap },
        gate: vec![own.into(), "host".into(), GATE.into()],
        appears_within,
        sample_every,
        // One set to nothing is cargo told to use none.
        sccache: Sccache::of(|name| std::env::var_os(name)),
    };
    let reader = Reader::new(&starter.admission, programs, Some(signals.as_fd()));
    starter.run(job, reader, &signals).exit.leave()
}

/// What a command line asks for.
struct Wants {
    state: Option<OsString>,
    declared: claims::Needs,
    class: Class,
    kind: Option<String>,
    /// Never empty.
    command: Vec<OsString>,
}

impl Wants {
    fn read(args: Vec<OsString>, is_an_agents: bool) -> Result<Wants, String> {
        let mut wants = Wants {
            state: None,
            declared: claims::Needs {
                wsl_memory: None,
                wsl_ceiling: None,
                windows_memory: None,
                gpu: None,
                all_cores: false,
            },
            class: Class::Agent,
            kind: None,
            command: Vec::new(),
        };
        let mut args = Args(args.into_iter());
        while let Some(option) = args.next_option() {
            let option = option?;
            let name = option.name.clone();
            let declared = &mut wants.declared;
            match name.as_str() {
                "--memory" => declared.wsl_ceiling = Some(args.bytes(option)?),
                "--hold" => declared.wsl_memory = Some(args.bytes(option)?),
                "--windows-memory" => declared.windows_memory = Some(args.bytes(option)?),
                "--card" => {
                    let value = args.value(option)?;
                    declared.gpu = Some(match value.to_str() {
                        Some("whole") => GpuNeed::Whole,
                        _ => GpuNeed::Memory(bytes(&value).ok_or_else(|| {
                            format!(
                                "--card {} is not a size: write whole, or the GiB it needs, \
                                 like 6 or 0.5",
                                value.display()
                            )
                        })?),
                    });
                }
                "--all-cores" => match option.value {
                    None => declared.all_cores = true,
                    Some(_) => return Err("--all-cores takes no value".into()),
                },
                "--class" => {
                    let value = args.value(option)?;
                    wants.class = match value.to_str() {
                        Some("user") => Class::User,
                        Some("agent") => Class::Agent,
                        Some("can-wait") => Class::CanWait,
                        _ => {
                            return Err(format!(
                                "--class {} is none: write user, agent or can-wait",
                                value.display()
                            ));
                        }
                    };
                }
                "--kind" => {
                    let value = args.value(option)?;
                    let kind = value.to_str().filter(|kind| is_a_kind(kind));
                    let why = || {
                        format!(
                            "--kind {} is none: write at most 64 of a to z, 0 to 9 and ._:-",
                            value.display()
                        )
                    };
                    wants.kind = Some(kind.ok_or_else(why)?.to_owned());
                }
                "--state" => wants.state = Some(args.value(option)?),
                _ => return Err(format!("{name} is no option of it")),
            }
        }
        wants.command = args.0.collect();
        if wants.command.is_empty() {
            return Err("There is no command: write it after --".into());
        }
        let declared = &wants.declared;
        if let (Some(hold), Some(most)) = (declared.wsl_memory, declared.wsl_ceiling)
            && hold > most
        {
            return Err("--hold is more than --memory, which is the most it may use".into());
        }
        if wants.class == Class::User && is_an_agents {
            return Err(
                "--class user is for what the user starts: from an agent's session write agent \
                 or can-wait"
                    .into(),
            );
        }
        Ok(wants)
    }
}

fn is_a_kind(kind: &str) -> bool {
    let is_known = |b: u8| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b':' | b'-');
    (1..=64).contains(&kind.len()) && kind.bytes().all(is_known)
}

/// The words of a command line, up to its `--`.
struct Args<I>(I);

struct Given {
    name: String,
    /// Of `--name=value`.
    value: Option<OsString>,
}

impl<I: Iterator<Item = OsString>> Args<I> {
    /// None at the end or after `--`: what is left is the command.
    fn next_option(&mut self) -> Option<Result<Given, String>> {
        let word = self.0.next().filter(|word| word != "--")?;
        let Some(text) = word.to_str().filter(|text| text.starts_with("--")) else {
            let why = format!(
                "{} is no option: write -- before the command",
                word.display()
            );
            return Some(Err(why));
        };
        let (name, value) = match text.split_once('=') {
            Some((name, value)) => (name, Some(value.into())),
            None => (text, None),
        };
        let name = name.to_owned();
        Some(Ok(Given { name, value }))
    }

    fn value(&mut self, option: Given) -> Result<OsString, String> {
        let value = option
            .value
            .or_else(|| self.0.next().filter(|word| word != "--"));
        value.ok_or_else(|| format!("{} needs a value", option.name))
    }

    fn bytes(&mut self, option: Given) -> Result<u64, String> {
        let name = option.name.clone();
        let value = self.value(option)?;
        bytes(&value).ok_or_else(|| {
            format!(
                "{name} {} is not a size: write how many GiB, more than 0, like 4 or 0.5",
                value.display()
            )
        })
    }
}

/// GiB as they are written, in bytes; none unless it is some.
fn bytes(gib: &OsStr) -> Option<u64> {
    let gib: f64 = gib.to_str()?.parse().ok()?;
    let bytes = in_bytes(gib)?;
    (bytes > 0).then_some(bytes)
}

fn in_bytes(gib: f64) -> Option<u64> {
    (0. ..=MOST_GIB)
        .contains(&gib)
        .then_some((gib * GIB) as u64)
}

/// What the state folder's `settings.toml` says.
struct Settings {
    admission: Admission,
    swap: u64,
    programs: Programs,
    appears_within: Duration,
    sample_every: Duration,
    /// The private workspaces, in which no job's folder is recorded.
    private: PrivateList,
}

/// Each time in seconds. What is not said is as heavy and gpu-lock have it,
/// where they have it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    slice: PathBuf,
    pool_gib: f64,
    swap_gib: Option<f64>,
    wsl_floor_gib: Option<f64>,
    windows_floor_gib: Option<f64>,
    card_headroom_gib: Option<f64>,
    all_core_jobs: Option<usize>,
    windows_ramp_s: Option<f64>,
    front_after_s: Option<f64>,
    repeated_within_s: Option<f64>,
    repeat_every_s: Option<f64>,
    look_every_s: Option<f64>,
    sample_every_s: Option<f64>,
    starts_within_s: Option<f64>,
    windows: Option<PathBuf>,
    card: Option<PathBuf>,
    #[serde(default)]
    hand_back: Vec<String>,
    /// The shared list `[host] private_workspaces` names in the node's config.
    private_workspaces: Option<PathBuf>,
    /// Other trees than the kernel's, which tests have.
    cgroups: Option<PathBuf>,
    proc: Option<PathBuf>,
}

impl Settings {
    fn read(folder: &Path) -> Result<Settings, String> {
        Settings::read_from(&folder.join(SETTINGS), folder).map(|(settings, _)| settings)
    }

    /// What `file` says of the state `folder`, and its text.
    fn read_from(file: &Path, folder: &Path) -> Result<(Settings, String), String> {
        let read = || -> Result<(Settings, String), String> {
            // A job is told of it, and may be in another folder.
            let folder = std::path::absolute(folder).map_err(|error| error.to_string())?;
            let text = std::fs::read_to_string(file).map_err(|error| error.to_string())?;
            let written: Written = toml::from_str(&text).map_err(|error| error.to_string())?;
            Ok((Settings::of(folder, written)?, text))
        };
        read().map_err(|why| {
            let why = why.trim_end();
            format!("Host's settings cannot be read ({}: {why})", file.display())
        })
    }

    fn of(folder: PathBuf, written: Written) -> Result<Settings, String> {
        let size = |name: &str, given: Option<f64>, default: f64| {
            in_bytes(given.unwrap_or(default)).ok_or_else(|| format!("{name} is not a size in GiB"))
        };
        let time = |name: &str, given: Option<f64>, default: f64| {
            let seconds = given.unwrap_or(default);
            let is_one = seconds > 0. && seconds <= MOST_SECONDS;
            is_one
                .then(|| Duration::from_secs_f64(seconds))
                .ok_or_else(|| format!("{name} is not a time in seconds"))
        };
        let ms = |time: Duration| time.as_millis() as u64;
        may_be_ours(&written.slice)?;
        let pool = size("pool_gib", Some(written.pool_gib), 0.)?;
        if pool == 0 {
            return Err("pool_gib is 0, so no job could ever start".into());
        }
        let proc = written.proc.unwrap_or_else(|| "/proc".into());
        let meminfo = proc.join("meminfo");
        let memory = std::fs::read_to_string(&meminfo)
            .map_err(|error| error.to_string())
            .and_then(|text| machine::meminfo(&text))
            .map_err(|why| format!("{}: {why}", meminfo.display()))?;
        let program = |path: PathBuf| Program {
            path,
            // One of Windows' starts in no folder of WSL's.
            folder: Some("/".into()),
            within: PROGRAM_WITHIN,
        };
        Ok(Settings {
            swap: size("swap_gib", written.swap_gib, 2.)?,
            programs: Programs {
                windows: written.windows.map(program),
                card: written.card.map(program),
                fails_after: FAILS_AFTER,
                windows_recent_for: WINDOWS_RECENT_FOR,
                hand_back: written.hand_back.into_iter().map(Into::into).collect(),
            },
            appears_within: time("starts_within_s", written.starts_within_s, 60.)?,
            sample_every: time("sample_every_s", written.sample_every_s, 0.2)?,
            private: PrivateList {
                list: written.private_workspaces,
                home: std::env::var_os("HOME").map(PathBuf::from),
            },
            admission: Admission {
                record: folder.join("claims.jsonl"),
                folder,
                cgroups: written.cgroups.unwrap_or_else(|| "/sys/fs/cgroup".into()),
                job_slice: written.slice,
                proc,
                limits: engine::Settings {
                    pool,
                    wsl_total: memory.total,
                    wsl_floor: size("wsl_floor_gib", written.wsl_floor_gib, 8.)?,
                    windows_floor: size("windows_floor_gib", written.windows_floor_gib, 4.)?,
                    windows_ramp_ms: ms(time("windows_ramp_s", written.windows_ramp_s, 180.)?),
                    all_core_jobs: written.all_core_jobs.unwrap_or(2),
                    card_headroom: size("card_headroom_gib", written.card_headroom_gib, 0.5)?,
                    front_after_ms: ms(time("front_after_s", written.front_after_s, 600.)?),
                    repeated_within_ms: ms(time(
                        "repeated_within_s",
                        written.repeated_within_s,
                        30.,
                    )?),
                },
                ages: Ages::default(),
                meter_tells_within: METER_TELLS_WITHIN,
                look_every: time("look_every_s", written.look_every_s, 5.)?,
                repeat_every: time("repeat_every_s", written.repeat_every_s, 10.)?,
                tell,
            },
        })
    }
}

/// Whether Host may start jobs in the slice: a path below the cgroup root to
/// the one slice the meter knows Host's jobs by, and never one that heavy
/// starts jobs or the user's own apps in.
fn may_be_ours(slice: &Path) -> Result<(), String> {
    let mut parts = Vec::new();
    for part in slice.components() {
        match part {
            Component::Normal(part) => parts.push(part.to_string_lossy()),
            _ => return Err("slice is not a path below the cgroup root".into()),
        }
    }
    let is_heavys = |part: &str| {
        ["heavyjobs", "wisqi"].iter().any(|name| {
            let below = part.strip_prefix(name);
            below.is_some_and(|rest| {
                rest == ".slice" || rest.starts_with('-') && rest.ends_with(".slice")
            })
        })
    };
    if parts.iter().any(|part| is_heavys(part)) {
        return Err("slice is heavy's, whose jobs Host does not know: name another".into());
    }
    if parts.last().is_none_or(|last| *last != HOST_SLICE) {
        return Err(format!(
            "slice does not end in {HOST_SLICE}: jobs in another would be missing from the \
             meter, the events and the pages"
        ));
    }
    Ok(())
}

/// The name each harness gives its conversation's id in the environment.
const HARNESSES: [(&str, &str); 3] = [
    ("CLAUDE_CODE_SESSION_ID", "claude-code"),
    ("CODEX_THREAD_ID", "codex"),
    ("FREEHAND_SESSION", "freehand"),
];

fn is_an_agents(var: &impl Fn(&str) -> Option<OsString>) -> bool {
    HARNESSES.iter().any(|(name, _)| var(name).is_some())
}

/// As heavy tells it, from the environment.
fn session(var: &impl Fn(&str) -> Option<OsString>) -> Measured<AskingSession> {
    let tmux_pane = var("TMUX_PANE").and_then(token);
    let of = HARNESSES.iter().find_map(|(name, harness)| {
        let value = var(name)?;
        // Freehand's is a folder.
        let key = Path::new(&value).file_name().map(OsStr::to_owned);
        Some(((*harness).to_owned(), key.and_then(token)))
    });
    let (harness, key) = of.map_or((None, None), |(harness, key)| (Some(harness), key));
    if tmux_pane.is_none() && harness.is_none() {
        return Measured::not("its environment names no session");
    }
    Measured::Value(AskingSession {
        tmux_pane,
        harness,
        key,
    })
}

/// A plain short word, and no text that could carry anything.
fn token(value: OsString) -> Option<String> {
    let value = value.into_string().ok()?;
    let is_plain = |b: u8| b.is_ascii_alphanumeric() || b"_.:%-".contains(&b);
    ((1..=128).contains(&value.len()) && value.bytes().all(is_plain)).then_some(value)
}

/// As the meter finds it.
fn project_folder(private: &PrivateList) -> Measured<String> {
    match std::env::current_dir() {
        Ok(here) => private::project_folder(&here, private).into(),
        Err(error) => Measured::not(format!("its working folder: {error}")),
    }
}

fn user() -> UserRef {
    // SAFETY: it only reads.
    let uid = unsafe { libc::getuid() };
    let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    let name = passwd.lines().find_map(|line| {
        let fields: Vec<&str> = line.split(':').collect();
        (fields.get(2)?.parse() == Ok(uid)).then(|| fields[0].to_owned())
    });
    UserRef { uid, name }
}

/// As long and as plain as heavy's.
fn new_claim() -> std::io::Result<String> {
    let id = std::fs::read_to_string("/proc/sys/kernel/random/uuid")?;
    Ok(id.trim().replace('-', ""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heavys_slices_are_never_hosts() {
        let user = "user.slice/user-1000.slice/user@1000.service";
        for slice in [
            format!("{user}/heavyjobs.slice"),
            format!("{user}/heavyjobs.slice/heavyjobs-host.slice"),
            "heavyjobs-host.slice".into(),
        ] {
            let why = may_be_ours(Path::new(&slice)).unwrap_err();
            assert!(why.contains("heavy's"), "{why}");
        }
        for slice in [
            "",
            "/hostjobs.slice",
            "../hostjobs.slice",
            "hostjobs.slice/a.scope",
        ] {
            assert!(may_be_ours(Path::new(slice)).is_err(), "{slice}");
        }
        let hosts = format!("{user}/hostjobs.slice");
        may_be_ours(Path::new(&hosts)).unwrap();
        // What may be named is what the meter counts (ahjo-5ebu).
        assert!(crate::meter::is_job(&format!("{hosts}/host-a.scope")));
        for slice in ["jobs.slice", "hostjobs.slice/hostjobs-a.slice"] {
            let why = may_be_ours(Path::new(slice)).unwrap_err();
            assert!(why.contains("hostjobs.slice"), "{why}");
        }
    }

    #[test]
    fn a_session_is_told_as_heavy_tells_it() {
        let of = |variables: &'static [(&str, &str)]| {
            move |name: &str| {
                let found = variables.iter().find(|(known, _)| *known == name);
                found.map(|(_, value)| OsString::from(value))
            }
        };
        let none = of(&[]);
        assert!(session(&none).value().is_none() && !is_an_agents(&none));
        let pane = of(&[("TMUX_PANE", "%4")]);
        assert!(!is_an_agents(&pane));
        let told = session(&pane);
        assert_eq!(told.value().unwrap().tmux_pane.as_deref(), Some("%4"));
        let freehand = of(&[("FREEHAND_SESSION", "/state/a-1")]);
        assert!(is_an_agents(&freehand));
        let told = session(&freehand);
        let told = told.value().unwrap();
        assert_eq!(told.harness.as_deref(), Some("freehand"));
        assert_eq!(told.key.as_deref(), Some("a-1"));
        let odd = session(&of(&[("CODEX_THREAD_ID", "some words")]));
        assert_eq!(odd.value().unwrap().key, None);
    }
}
