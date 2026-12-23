//! What is told whoever asked for a job, or for other room for one: the
//! program's name and never its arguments, and sizes in GiB, as they are asked
//! for.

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
        said.push("No job runs".into());
    }
    said.extend(repaired.jobs.iter().map(keeps));
    match repaired.ended {
        0 => {}
        1 => said.push("1 job that had been given room runs no more".into()),
        n => said.push(format!("{n} jobs that had been given room run no more")),
    }
    said.push(
        "Lost: the requests that waited, and the jobs that had room but had not begun. Each ends \
         with exit code 69 or 125: start it again"
            .into(),
    );
    said.push(
        "Lost: what was kept of the graphics card for the user, if any was. It is to be kept \
         anew"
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
        Figures::RecordCutShort => {
            ". That is the most it may have: a line of the record is cut short, which may have \
             told of a change"
        }
        Figures::NotInRecord => {
            ". That is the most it may have, until it ends: the record does not tell what it was \
             given"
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
