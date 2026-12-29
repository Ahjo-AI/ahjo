//! What is told whoever asked for a job, or for other room for one: the
//! program's name and never its arguments, and sizes in GiB, as they are asked
//! for.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ahjo_admission::{CardNeed, Limit, Needs, Refused, Settings, Shortfall};
use ahjo_host_contract::claims::{self, FigureFrom, JobMeasured, WaitReason};

use super::{Figures, Repaired, RepairedJob};

/// At most so often is it told why a job waits.
const BETWEEN: Duration = Duration::from_secs(60);

/// What is less is not told apart from nothing.
const SMALLEST: u64 = (1 << 30) / 200;

pub(super) fn gib(bytes: u64) -> String {
    let text = format!("{:.2}", bytes as f64 / (1_u64 << 30) as f64);
    match text.trim_end_matches('0').trim_end_matches('.') {
        "0" if bytes > 0 => "under 0.01 GiB".into(),
        text => format!("{text} GiB"),
    }
}

/// What a job that uses every core is told instead of filling the disk.
pub(super) fn disk_is_low(program: &str, free: u64, floor: u64) -> String {
    format!(
        "{program} was not started: the disk it is started on has {} free, and a build needs {} \
         to begin (disk_floor_gib). Delete build output that nobody uses, such as the target \
         folder of a finished worktree, and start it again",
        gib(free),
        gib(floor)
    )
}

/// Which reason to wait was told last, and when.
#[derive(Default)]
pub(super) struct Told(Option<(WaitReason, bool, Instant)>);

impl Told {
    /// Whether to tell this reason `now`: another one than the last.
    pub fn is_to_tell(&mut self, reason: WaitReason, behind_another: bool, now: Instant) -> bool {
        if let Some((last, was_behind, at)) = self.0
            && ((last, was_behind) == (reason, behind_another)
                || now.saturating_duration_since(at) < BETWEEN)
        {
            return false;
        }
        self.0 = Some((reason, behind_another, now));
        true
    }
}

/// A change `is_more` than what its job has.
pub(super) fn why_it_waits(
    reason: WaitReason,
    short: &Shortfall,
    behind_another: bool,
    is_more: bool,
) -> String {
    if behind_another {
        return "it fits, and room is kept for a request before it".into();
    }
    let more = if is_more { " more" } else { "" };
    let needed = gib(short.needed);
    let available = gib(short.available.unwrap_or(0));
    match reason {
        WaitReason::Pool => {
            format!("it needs {needed}{more} of the memory for jobs, which has {available} free")
        }
        WaitReason::PoolSilent => "what the running jobs hold could not be read".into(),
        WaitReason::WslFloor => format!(
            "WSL needs {needed} free, with what stays free and what running jobs may still take, \
             and has {available}"
        ),
        WaitReason::WslSilent => "WSL's free memory could not be read".into(),
        // A repaired ledger has a job of which nobody knows.
        WaitReason::WindowsFloor if short.needed == u64::MAX => {
            "a job runs that may still take any of Windows' memory: what it needs is not known, \
             and it is given some minutes to take it"
                .into()
        }
        WaitReason::WindowsFloor => {
            format!("Windows needs {needed} free, with what stays free, and has {available}")
        }
        WaitReason::WindowsSilent => "Windows did not say how much memory it has free".into(),
        WaitReason::Cores => "as many jobs that use every core run as may".into(),
        WaitReason::GpuReservation => "the user keeps the graphics card".into(),
        WaitReason::GpuBusy => "the graphics card is in use".into(),
        WaitReason::GpuMemory => {
            format!("it needs {needed}{more} of the graphics card, which has {available} for it")
        }
        WaitReason::GpuSilent => "the graphics card did not say how much memory it has free".into(),
        _ => "there is no room yet".into(),
    }
}

pub(super) const THE_CHANGE: &str = "The change";

pub(super) const ONE_CHANGE_AT_A_TIME: &str =
    "This job waits for another change already, and only one is made at a time";

pub(super) fn above_its_ceiling(needs: &Needs) -> String {
    format!(
        "This job may use {} at most, so {} cannot be reserved for it. Trying again will not \
         help: start it with more --memory",
        gib(needs.ceiling),
        gib(needs.hold)
    )
}

pub(super) fn not_yet(why: &str) -> String {
    format!(
        "This job keeps the room it has: there is not more for it yet, {why}. With --wait it \
         waits for that"
    )
}

/// Why a change is not made and does not wait, of a job that `had` this.
pub(super) fn no_change(had: &Needs, short: &Shortfall, why: Refused) -> String {
    if (had.card, short.limit) == (Some(CardNeed::Whole), Limit::Card)
        && why == Refused::DoesNotFitAlone
    {
        return format!(
            "This job keeps the room it has: it has the whole graphics card, of which jobs may \
             use {}, and {} is more. Ask for no more than that",
            gib(short.available.unwrap_or(0)),
            gib(short.needed)
        );
    }
    let more = match short.limit {
        Limit::Card => format!("{} more of the graphics card", gib(short.needed)),
        _ => "that much more memory".into(),
    };
    let why = match why {
        Refused::AboveMachine => return never_fits(THE_CHANGE, short),
        Refused::DoesNotFitAlone => format!(
            "there would not be {more} even with every other job of Host's ended. Ask for less, \
             or again once other programs are closed"
        ),
        Refused::WaitsForEachOther => format!(
            "{more} would come free only once another job ends that waits for more itself, and \
             the two would wait for each other. Ask for less, or again once that job has ended"
        ),
    };
    format!("This job keeps the room it has: {why}")
}

pub(super) fn has_now(needs: &Needs) -> String {
    let card = match needs.card {
        Some(CardNeed::Whole) => "the whole graphics card".into(),
        Some(CardNeed::Memory(memory)) => format!("{} of the graphics card", gib(memory)),
        None => "none of the graphics card".into(),
    };
    format!(
        "This job now has {} of memory reserved, and {card}",
        gib(needs.hold)
    )
}

pub(super) fn never_fits(program: &str, short: &Shortfall) -> String {
    let needed = gib(short.needed);
    let available = short.available.map_or("an unknown amount".into(), gib);
    let why = match short.limit {
        Limit::Pool => {
            format!("it may use {needed} of memory, and all jobs together have {available}")
        }
        Limit::WslFloor => format!("it needs {needed} of WSL's memory, and at most {available} is"),
        Limit::WindowsFloor => {
            format!("it needs {needed} of Windows' memory, and at most {available} is")
        }
        Limit::Card => {
            format!("it needs {needed} of the graphics card, and at most {available} is")
        }
        Limit::Cores => "no job that uses every core may run".into(),
    };
    let there = match short.limit {
        Limit::Pool | Limit::Cores => "",
        _ => " there for it",
    };
    format!("{program} can never fit: {why}{there}. Trying again will not help: ask for less")
}

/// Of a request that waited its time ([`Refused::DoesNotFitAlone`]): other
/// programs use what it needs, and may not later.
pub(super) fn does_not_fit_alone(
    program: &str,
    short: &Shortfall,
    needs: &Needs,
    limits: &Settings,
) -> String {
    let available = gib(short.available.unwrap_or(0));
    let why = match short.limit {
        Limit::WslFloor => format!(
            "it needs {} of WSL's memory beside the {} that always stay free, and only \
             {available} would be free in all",
            gib(needs.hold),
            gib(limits.wsl_floor)
        ),
        Limit::Card => format!(
            "it needs {} of the graphics card, and only {available} would be free for it beside \
             the {} that always stay free",
            gib(short.needed),
            gib(limits.card_headroom)
        ),
        // A request waits for Windows' memory however long it takes, and only
        // Host's jobs take from the others.
        Limit::WindowsFloor | Limit::Pool | Limit::Cores => return never_fits(program, short),
    };
    format!(
        "{program} does not fit now, even with no other job of Host's running: {why}. It may once \
         other programs are closed, or if you ask for less"
    )
}

pub(super) fn takes_the_pool(program: &str, from: &FigureFrom) -> String {
    let instead = match from {
        FigureFrom::Declared => "",
        _ => ". Give --memory the GiB it needs at most, and others can",
    };
    format!(
        "{program} reserves all of the memory for jobs, so no other job starts beside it{instead}"
    )
}

/// Relays read it from a command's output, for how much of its time was
/// waiting (`queue_ms` in `engine/relays`).
pub(super) fn waited(seconds: u64) -> String {
    format!("it waited {seconds} s for room")
}

pub(super) fn starts(program: &str, needs: &Needs, from: &FigureFrom) -> String {
    let from = match from {
        FigureFrom::Declared => "as asked for",
        FigureFrom::Estimated { .. } => "from what such jobs held before",
        FigureFrom::Default => "as nothing is known of such jobs",
    };
    let mut also = String::new();
    if needs.windows > 0 {
        also += &format!(", {} of Windows' memory", gib(needs.windows));
    }
    match needs.card {
        Some(CardNeed::Whole) => also += ", the whole graphics card",
        Some(CardNeed::Memory(memory)) => {
            also += &format!(", {} of the graphics card", gib(memory))
        }
        None => {}
    }
    format!(
        "{program} starts: {} of memory is reserved for it, {from}, and it may use {} at most{also}",
        gib(needs.hold),
        gib(needs.ceiling)
    )
}

pub(super) fn ended(program: &str, declared: &claims::Needs, measured: &JobMeasured) -> String {
    let declared = match (declared.wsl_memory, declared.wsl_ceiling) {
        (None, None) => "nothing".into(),
        (Some(hold), Some(ceiling)) if hold != ceiling => {
            format!("{} and at most {}", gib(hold), gib(ceiling))
        }
        (Some(memory), _) | (None, Some(memory)) => gib(memory),
    };
    let at_least = if measured.hit_ceiling {
        "at least "
    } else {
        ""
    };
    let most = |bytes: Option<u64>| match bytes {
        // "At least under" that would say nothing.
        Some(bytes) if bytes < SMALLEST => gib(bytes),
        Some(bytes) => format!("{at_least}{}", gib(bytes)),
        None => "an unknown amount".into(),
    };
    let killed = match measured.killed_for_memory {
        true => ". The kernel ended a process of it that wanted more memory than it may use",
        false => "",
    };
    format!(
        "{program} ended: declared {declared}, held {}, touched {}{killed}",
        most(measured.held),
        most(measured.touched)
    )
}

pub(super) fn closed(aside: &[PathBuf]) -> Vec<String> {
    let mut said = vec!["Host gives out no room here any more".into()];
    said.extend(aside.iter().map(|file| format!("Kept: {}", file.display())));
    said
}

/// Whose room it is, as far as the record tells.
pub(super) struct Whose {
    pub program: Option<String>,
    pub project: Option<String>,
    pub claim: String,
}

pub(super) struct NowHas {
    pub whose: Whose,
    pub needs: Needs,
    pub for_ms: u64,
    /// Whether it can be told that the job runs.
    pub is_told: bool,
}

pub(super) struct NowWaits {
    pub whose: Whose,
    pub needs: Needs,
    pub for_ms: u64,
    pub is_change: bool,
    /// The last one told, and whether it was behind another request.
    pub reason: Option<(WaitReason, bool)>,
}

pub(super) fn room(
    pool: u64,
    has: &[NowHas],
    waits: &[NowWaits],
    kept: Option<CardNeed>,
) -> Vec<String> {
    let reserved = has.iter().map(|job| job.needs.hold).sum();
    let mut said = vec![format!(
        "{} of the {} of memory for jobs is reserved",
        gib(reserved),
        gib(pool)
    )];
    if let Some(card) = kept {
        said.push(user_keeps(
            card,
            has.iter().filter(|job| job.needs.card.is_some()).count(),
        ));
    }
    said.extend(has.iter().map(|job| {
        let unsure = if job.is_told {
            ""
        } else {
            ". Whether it still runs cannot be told"
        };
        format!(
            "{} has {}, for {}{unsure}",
            of_whom(&job.whose),
            all_of(&job.needs),
            for_how_long(job.for_ms)
        )
    }));
    if has.is_empty() {
        let none = match waits.is_empty() {
            true => "No job runs or waits",
            false => "No job runs",
        };
        said.push(none.into());
    }
    said.extend(waits.iter().map(|asked| {
        let to_have = if asked.is_change { " to have" } else { "" };
        let why = match asked.reason {
            None => "it was not answered yet",
            Some((_, true)) => "room is kept for a request before it",
            Some((reason, false)) => in_short(reason),
        };
        format!(
            "{} waits{to_have} for {}, since {}: {why}",
            of_whom(&asked.whose),
            all_of(&asked.needs),
            for_how_long(asked.for_ms)
        )
    }));
    said
}

/// What was said once the user keeps the card, of which `jobs` have some.
pub(super) fn user_keeps(card: CardNeed, jobs: usize) -> String {
    let kept = match card {
        CardNeed::Whole => "the whole graphics card".into(),
        CardNeed::Memory(memory) => format!("{} of the graphics card", gib(memory)),
    };
    let until = match jobs {
        0 => String::new(),
        1 => ". 1 job that has some of it runs on until it ends".into(),
        n => format!(". {n} jobs that have some of it run on until they end"),
    };
    format!("The user keeps {kept}{until}")
}

fn of_whom(whose: &Whose) -> String {
    let program = whose.program.as_deref().unwrap_or("A job without a name");
    let claim: String = whose.claim.chars().take(8).collect();
    match &whose.project {
        Some(project) => format!("{program} ({project}, {claim})"),
        None => format!("{program} ({claim})"),
    }
}

fn all_of(needs: &Needs) -> String {
    let mut all = format!("{} of memory", gib(needs.hold));
    if needs.windows > 0 {
        all += &format!(", {} of Windows' memory", gib(needs.windows));
    }
    match needs.card {
        Some(CardNeed::Whole) => all += ", the whole graphics card",
        Some(CardNeed::Memory(memory)) => all += &format!(", {} of the graphics card", gib(memory)),
        None => {}
    }
    all
}

fn for_how_long(ms: u64) -> String {
    match ms / 1000 {
        s @ 0..60 => format!("{s} s"),
        s @ 60..3600 => format!("{} min", s / 60),
        s => format!("{} h {} min", s / 3600, s % 3600 / 60),
    }
}

fn in_short(reason: WaitReason) -> &'static str {
    match reason {
        WaitReason::Pool => "the memory for jobs is taken",
        WaitReason::WslFloor => "WSL has too little memory free",
        WaitReason::WindowsFloor => "Windows has too little memory free",
        WaitReason::Cores => "as many jobs that use every core run as may",
        WaitReason::GpuReservation => "the user keeps the graphics card",
        WaitReason::GpuBusy => "the graphics card is in use",
        WaitReason::GpuMemory => "the graphics card has too little memory for it",
        WaitReason::PoolSilent
        | WaitReason::WslSilent
        | WaitReason::WindowsSilent
        | WaitReason::GpuSilent => "what is free could not be read",
        _ => "there is no room yet",
    }
}

pub(super) fn repaired(repaired: &Repaired) -> Vec<String> {
    let mut said = vec![match &repaired.kept {
        Some(kept) => format!(
            "Host's ledger is made again. The broken one is kept as {}",
            kept.display()
        ),
        None => "Host's ledger is made again. There was none to keep".into(),
    }];
    if let Some(why) = &repaired.record_not_read {
        said.push(format!(
            "The record could not be read, so nothing is known of any job but its scope: {why}"
        ));
    }
    if repaired.jobs.is_empty() {
        said.push(format!("No job runs in {}", repaired.slice.display()));
    }
    said.extend(repaired.jobs.iter().map(keeps));
    if repaired
        .jobs
        .iter()
        .any(|job| job.figures != Figures::Record)
    {
        said.push(
            "A job that has the most it may can say from inside that it needs less: ahjo host \
             change --hold <GiB>, or --card 0"
                .into(),
        );
    }
    match repaired.ended {
        0 => {}
        1 => said.push("1 job that had been given room runs no more".into()),
        n => said.push(format!("{n} jobs that had been given room run no more")),
    }
    if repaired.ended_with_starter > 0 {
        said.push(format!(
            "Look: what started {} of these still runs. That is right for a job that was about to \
             begin or has just ended. But if its job runs, it is not in {}: then settings.toml \
             names another slice than the job's, and its room is given to others too. Set the \
             slice right, move ledger.json away and use ahjo host repair again",
            repaired.ended_with_starter,
            repaired.slice.display()
        ));
    }
    said.push(
        "Lost: the requests that waited, and the jobs that had room but had not begun. Each ends \
         with exit code 69 or 125: start it again"
            .into(),
    );
    said
}

fn keeps(job: &RepairedJob) -> String {
    let needs = &job.needs;
    let mut room = format!("{} of memory", gib(needs.hold));
    if needs.windows > 0 && needs.windows < u64::MAX {
        room += &format!(", {} of Windows' memory", gib(needs.windows));
    }
    match needs.card {
        Some(CardNeed::Whole) => room += ", the whole graphics card",
        Some(CardNeed::Memory(0)) => room += ", what the others leave of the graphics card",
        Some(CardNeed::Memory(memory)) => {
            room += &format!(", {} of the graphics card", gib(memory))
        }
        None => {}
    }
    let program = job.program.as_deref().unwrap_or("A job");
    let why = match job.figures {
        Figures::Record => "",
        Figures::MayHaveChanged => {
            ". That is the most it may have: the record may lack a change of it"
        }
        Figures::NotInRecord => {
            ". That is the most it may have: the record does not tell what it was given"
        }
    };
    format!("{program} runs on and keeps {room} ({}){why}", job.unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    #[test]
    fn sizes_are_said_in_gib() {
        let said = [0, 1, GIB / 4, GIB, 3 * GIB + GIB / 5, 10 * GIB].map(gib);
        let expected = [
            "0 GiB",
            "under 0.01 GiB",
            "0.25 GiB",
            "1 GiB",
            "3.2 GiB",
            "10 GiB",
        ];
        assert_eq!(said, expected);
    }

    #[test]
    fn a_pool_without_jobs_does_not_read_as_a_full_one() {
        let waits = NowWaits {
            whose: Whose {
                program: Some("cargo".into()),
                project: None,
                claim: "0123456789".into(),
            },
            needs: Needs {
                hold: GIB,
                ceiling: GIB,
                windows: 0,
                card: None,
                all_cores: false,
            },
            for_ms: 0,
            is_change: false,
            reason: None,
        };
        let none = room(16 * GIB, &[], &[], None);
        assert_eq!(none[1..], ["No job runs or waits"]);
        let one_waits = room(16 * GIB, &[], &[waits], None);
        assert_eq!(one_waits[1], "No job runs");
    }

    #[test]
    fn a_reason_is_told_when_it_changes_and_at_most_once_a_minute() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut told = Told::default();
        assert!(told.is_to_tell(WaitReason::Pool, false, at(0)));
        assert!(!told.is_to_tell(WaitReason::Cores, false, at(59)));
        assert!(
            !told.is_to_tell(WaitReason::Pool, false, at(61)),
            "the same"
        );
        assert!(told.is_to_tell(WaitReason::Pool, true, at(62)));
        assert!(!told.is_to_tell(WaitReason::Cores, false, at(121)));
        assert!(told.is_to_tell(WaitReason::Cores, false, at(122)));
    }

    #[test]
    fn a_repair_names_the_slice_it_looked_in_and_says_what_may_be_wrong() {
        let mut found = Repaired {
            kept: None,
            jobs: Vec::new(),
            slice: "jobs.slice".into(),
            ended: 2,
            ended_with_starter: 0,
            record_not_read: None,
        };
        let said = repaired(&found);
        assert_eq!(said[1], "No job runs in jobs.slice");
        assert!(!said.iter().any(|line| line.contains("settings.toml")));
        found.ended_with_starter = 1;
        let said = repaired(&found);
        assert!(said[3].contains("what started 1 of these still runs"));
        assert!(said[3].contains("it is not in jobs.slice"), "{}", said[3]);

        let job = |figures| RepairedJob {
            program: None,
            unit: "host-a.scope".into(),
            needs: ahjo_admission::Needs {
                hold: GIB,
                ceiling: GIB,
                windows: 0,
                card: None,
                all_cores: false,
            },
            figures,
        };
        let can_say_less = |figures| {
            found.jobs = vec![job(figures)];
            let said = repaired(&found);
            said.iter().any(|line| line.contains("ahjo host change"))
        };
        let every = [
            Figures::Record,
            Figures::MayHaveChanged,
            Figures::NotInRecord,
        ];
        assert_eq!(every.map(can_say_less), [false, true, true]);
    }

    #[test]
    fn a_job_at_its_ceiling_held_at_least_what_was_seen() {
        let declared = claims::Needs {
            wsl_memory: None,
            wsl_ceiling: Some(4 * GIB),
            windows_memory: None,
            gpu: None,
            all_cores: false,
        };
        let mut measured = JobMeasured {
            held: Some(GIB),
            touched: Some(4 * GIB),
            swap_and_mapped: None,
            hit_ceiling: false,
            killed_for_memory: false,
        };
        assert_eq!(
            ended("cargo", &declared, &measured),
            "cargo ended: declared 4 GiB, held 1 GiB, touched 4 GiB"
        );
        measured.hit_ceiling = true;
        assert_eq!(
            ended("cargo", &declared, &measured),
            "cargo ended: declared 4 GiB, held at least 1 GiB, touched at least 4 GiB"
        );
    }
}
