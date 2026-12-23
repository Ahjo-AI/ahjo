//! The waits, the safety and the bars, as Markdown.

use std::collections::{BTreeMap, HashMap};

use ahjo_admission::Settings;
use anyhow::{Context, Result};

use crate::record::{Job, Machine, Record, Sample};
use crate::rules::{Estimate, Outcome, Rule, replay};

const GIB: u64 = 1 << 30;
const HOUR: f64 = 3_600_000.0;
const DAY_MS: u64 = 86_400_000;
/// The record's days are Finland's, in winter.
const UTC_OFFSET_MS: u64 = 2 * 3_600_000;
const WAITED_MS: u64 = 5_000;

/// heavy wrote down what running jobs had still to take at each decision.
/// Over the 263 of 536 looks with file pages enough to tell, the median
/// share of unmapped ones it had counted as used was 64 % (quartiles 36 and
/// 92).
const OLD: Rule = Rule::HeavyAndGpuLock { active_percent: 64 };
const OLD_LOW: Rule = Rule::HeavyAndGpuLock { active_percent: 0 };
const OLD_HIGH: Rule = Rule::HeavyAndGpuLock {
    active_percent: 100,
};

fn settings(machine: &Machine) -> Settings {
    Settings {
        pool: 16 * GIB,
        wsl_total: machine.wsl_total,
        wsl_floor: 8 * GIB,
        windows_floor: 4 * GIB,
        windows_ramp_ms: 180_000,
        all_core_jobs: 2,
        card_headroom: GIB / 2,
        front_after_ms: 600_000,
        repeated_within_ms: 30_000,
    }
}

fn day(job: &Job) -> u64 {
    (job.asked_at + UTC_OFFSET_MS) / DAY_MS
}

fn day_name(day: u64) -> String {
    // The record lies within one month, December 2026.
    const FIRST_OF_DECEMBER: u64 = 20_788;
    format!("12-{:02}", day - FIRST_OF_DECEMBER + 1)
}

/// Each job's wait. One turned away is charged `instead`: what it waited
/// under the rule it is compared with.
fn waits(jobs: &[Job], outcome: &Outcome, instead: Option<&[u64]>) -> Vec<u64> {
    let mut waits: Vec<u64> = jobs
        .iter()
        .zip(&outcome.started)
        .map(|(job, started)| started.map_or(0, |at| at - job.asked_at))
        .collect();
    for &(job, at, _) in &outcome.refused {
        waits[job] = instead.map_or(at - jobs[job].asked_at, |instead| instead[job]);
    }
    waits
}

fn never_started(outcome: &Outcome) -> usize {
    let waiting = outcome.started.iter().filter(|started| started.is_none());
    waiting.count() - outcome.refused.len()
}

fn hours(waits: impl IntoIterator<Item = u64>) -> f64 {
    waits.into_iter().sum::<u64>() as f64 / HOUR
}

fn at_part(waits: &[u64], part: f64) -> f64 {
    let mut sorted = waits.to_vec();
    sorted.sort_unstable();
    let last = sorted.len().saturating_sub(1) as f64;
    sorted
        .get((last * part) as usize)
        .map_or(0.0, |&w| w as f64 / 1000.0)
}

fn row(name: &str, jobs: &[Job], waits: &[u64], refused: usize) {
    let memory_only = jobs.iter().zip(waits).filter(|(job, _)| job.card.is_none());
    println!(
        "| {name} | {:.2} | {:.2} | {:.1} | {:.1} | {:.0} | {:.0} | {} | {refused} |",
        hours(waits.iter().copied()),
        hours(memory_only.map(|(_, &w)| w)),
        at_part(waits, 0.5),
        at_part(waits, 0.9),
        at_part(waits, 0.99),
        at_part(waits, 1.0),
        waits.iter().filter(|&&w| w > WAITED_MS).count(),
    );
}

#[derive(Default, Debug)]
struct Safety {
    pool: Breach,
    /// The same with [`MISSED`] added for each running job.
    pool_with_missed: Breach,
    floor: Breach,
    pool_by_peak: Breach,
    ceilings: Breach,
    /// Jobs that came to hold more than was reserved for them.
    over_hold: usize,
    /// By how much, the furthest first.
    furthest: Vec<(u64, usize)>,
}

#[derive(Default, Debug)]
struct Breach {
    times: usize,
    samples: usize,
    deepest: u64,
}

impl Breach {
    fn see(&mut self, over: u64, was_over: &mut bool) {
        if over > 0 {
            self.samples += 1;
            self.times += usize::from(!*was_over);
            self.deepest = self.deepest.max(over);
        }
        *was_over = over > 0;
    }

    fn print(&self, what: &str) {
        println!(
            "| {what} | {} | {:.1} | {:.2} |",
            self.times,
            (self.samples as u64 * STEP_MS) as f64 / 60_000.0,
            self.deepest as f64 / GIB as f64
        );
    }
}

/// More than any job held above its highest two-second sample: 1.6 GiB
/// was the most of 111 jobs, by a reader that looked every 0.1 s
/// (ahjo-ceh0, 2026-12-23).
const MISSED: u64 = 2 * GIB;

/// The meter's own step.
const STEP_MS: u64 = 2_000;

fn safety(jobs: &[Job], machine: &Machine, settings: &Settings, outcome: &Outcome) -> Safety {
    let mut found = Safety::default();
    let mut order: Vec<(u64, usize)> = outcome
        .started
        .iter()
        .enumerate()
        .filter_map(|(job, started)| Some(((*started)?, job)))
        .collect();
    order.sort_unstable();
    let mut live: Vec<(u64, usize)> = Vec::new();
    let (mut next, mut was) = (0, [false; 5]);
    let Some(mut now) = order.first().map(|first| first.0) else {
        return found;
    };
    while next < order.len() || !live.is_empty() {
        while order.get(next).is_some_and(|(started, _)| *started <= now) {
            live.push(order[next]);
            next += 1;
        }
        live.retain(|&(started, job)| now < started + jobs[job].ran_ms);
        let sum = |of: &dyn Fn(&Job, u64) -> u64| -> u64 {
            let each = live
                .iter()
                .map(|&(started, job)| of(&jobs[job], now - started));
            each.sum()
        };
        let pool = settings.pool;
        let other = machine.pool_other(now);
        let over = |held: u64| {
            if live.is_empty() {
                0
            } else {
                held.saturating_sub(pool)
            }
        };
        found.pool.see(over(sum(&Job::held) + other), &mut was[0]);
        let with_missed = |job: &Job, after| match job.samples.is_empty() {
            true => 0,
            false => (job.held(after) + MISSED).min(job.memory_peak.max(job.held(after))),
        };
        let held = sum(&with_missed) + other;
        found.pool_with_missed.see(over(held), &mut was[4]);
        let free = machine
            .wsl_without_jobs(now)
            .saturating_sub(sum(&Job::hard));
        let under = if live.is_empty() {
            0
        } else {
            settings.wsl_floor.saturating_sub(free)
        };
        found.floor.see(under, &mut was[1]);
        let peaks = sum(&|job, _| job.memory_peak);
        found.pool_by_peak.see(over(peaks), &mut was[2]);
        let ceilings = sum(&|job, _| job.stated.map_or(job.declared, |(_, ceiling)| ceiling));
        found.ceilings.see(over(ceilings), &mut was[3]);
        now += STEP_MS;
        if live.is_empty() && next < order.len() {
            now = now.max(order[next].0);
        }
    }
    let most = |job: &Job| job.samples.iter().map(|s| s.hard + s.mapped).max();
    let over = |job: usize| {
        most(&jobs[job])
            .unwrap_or(0)
            .saturating_sub(outcome.hold[job])
    };
    let over = order.iter().map(|&(_, job)| (over(job), job));
    found.furthest = over.filter(|(over, _)| *over > 0).collect();
    found.furthest.sort_unstable_by(|a, b| b.cmp(a));
    found.over_hold = found.furthest.len();
    found
}

fn verdict(what: &str, passed: bool, numbers: String) {
    let word = if passed { "pass" } else { "**fail**" };
    println!("| {what} | {numbers} | {word} |");
}

pub fn print(record: &Record, loads: &[String]) -> Result<()> {
    let Record {
        jobs,
        vanished,
        machine,
        counts,
    } = record;
    let settings = &settings(machine);
    let mut with_vanished = jobs.clone();
    with_vanished.extend(vanished.iter().cloned());
    with_vanished.sort_by_key(|job| (job.asked_at, job.claim.clone()));

    let host = Rule::Host(Estimate::LastTen);
    let runs = [
        (OLD, false),
        (host, false),
        (Rule::Host(Estimate::All), false),
        (Rule::Host(Estimate::Declared), false),
        (OLD, true),
        (host, true),
        (OLD_LOW, false),
        (OLD_HIGH, false),
    ];
    let outcomes: Vec<(Outcome, Safety)> = std::thread::scope(|threads| {
        let with_vanished = &with_vanished;
        let running: Vec<_> = runs
            .iter()
            .map(|&(rule, all)| {
                threads.spawn(move || {
                    let jobs = if all { with_vanished } else { jobs };
                    let outcome = replay(jobs, machine, settings, rule);
                    let safety = safety(jobs, machine, settings, &outcome);
                    (outcome, safety)
                })
            })
            .collect();
        running.into_iter().map(|run| run.join().unwrap()).collect()
    });

    println!("## The record\n");
    println!(
        "- {} jobs, {} askers that vanished",
        jobs.len(),
        vanished.len()
    );
    let cards = jobs.iter().filter(|job| job.card.is_some()).count();
    let whole = |job: &&Job| job.card == Some(ahjo_admission::CardNeed::Whole);
    println!(
        "- {cards} use the graphics card, {} of them all of it",
        jobs.iter().filter(whole).count()
    );
    for (what, count) in counts.iter().filter(|(_, count)| **count > 0) {
        println!("- {count} {what}");
    }
    println!(
        "- {} minutes, {} of them clamped: the jobs' samples held more than the pool's line",
        machine.minutes(),
        machine.clamped
    );

    let real: Vec<u64> = jobs.iter().map(Job::real_wait_ms).collect();
    let old = waits(jobs, &outcomes[0].0, Some(&real));
    println!("\n## Waits\n");
    println!(
        "| Run | Total h | Without card jobs h | Median s | p90 s | p99 s | Longest s | Over 5 s | Refused |"
    );
    println!("|---|---|---|---|---|---|---|---|---|");
    row("really", jobs, &real, 0);
    let names = [
        "heavy and gpu-lock, replayed",
        "Host",
        "Host, largest of all earlier",
        "Host, no estimates",
    ];
    for (name, (outcome, _)) in names.iter().zip(&outcomes) {
        let waits = waits(jobs, outcome, Some(&old));
        row(name, jobs, &waits, outcome.refused.len());
    }
    for (name, (outcome, _)) in ["old rules", "Host"].iter().zip(&outcomes[4..6]) {
        let waits = waits(&with_vanished, outcome, None);
        let name = format!("{name}, with the vanished");
        row(&name, &with_vanished, &waits, outcome.refused.len());
    }

    let ends = [("0 %", &outcomes[6].0), ("100 %", &outcomes[7].0)]
        .map(|(share, outcome)| (share, waits(jobs, outcome, Some(&real))));
    for (share, waits) in &ends {
        row(
            &format!("old rules, {share} of file cache counted as used"),
            jobs,
            waits,
            0,
        );
    }
    let never: Vec<usize> = outcomes.iter().map(|(o, _)| never_started(o)).collect();
    println!(
        "\nNever started, run by run (the 5th and 6th hold the vanished, who left): {never:?}"
    );

    let mut by_day: BTreeMap<u64, [u64; 3]> = BTreeMap::new();
    let new = waits(jobs, &outcomes[1].0, Some(&old));
    for (index, job) in jobs.iter().enumerate() {
        let sums = by_day.entry(day(job)).or_default();
        for (sum, waits) in sums.iter_mut().zip([&real, &old, &new]) {
            *sum += waits[index];
        }
    }
    println!("\n| Day | Really h | Old rules h | Host h |\n|---|---|---|---|");
    for (day, sums) in &by_day {
        let [real, old, new] = sums.map(|sum| sum as f64 / HOUR);
        println!("| {} | {real:.2} | {old:.2} | {new:.2} |", day_name(*day));
    }

    println!("\n## Safety\n");
    for (name, (_, safety)) in names.iter().zip(&outcomes) {
        println!(
            "{name}: {} jobs held more than was reserved.\n",
            safety.over_hold
        );
        println!("| Limit passed | Times | Minutes | Deepest GiB |\n|---|---|---|---|");
        safety.pool.print("pool, by samples");
        safety
            .pool_with_missed
            .print("pool, by samples and what they may miss");
        safety.floor.print("WSL floor, by samples");
        safety
            .pool_by_peak
            .print("pool, by each job's peak with cache");
        safety.ceilings.print("pool, by ceilings together");
        println!();
    }

    for (name, at) in [("Host", 1), ("Host, largest of all earlier", 2)] {
        let whole = |(job, hold): &(&Job, &u64)| **hold == job.declared;
        let holds = jobs.iter().zip(&outcomes[at].0.hold);
        let reserved: f64 = holds
            .clone()
            .map(|(job, &hold)| hold as f64 * job.ran_ms as f64)
            .sum();
        let far = outcomes[at]
            .1
            .furthest
            .iter()
            .filter(|(over, _)| *over > GIB);
        println!(
            "- {name}: {} jobs reserve all they declared; {} held over 1 GiB more than reserved; \
             {:.0} GiB-hours reserved",
            holds.filter(whole).count(),
            far.count(),
            reserved / GIB as f64 / HOUR
        );
    }
    println!("\n## Furthest over what Host reserved\n");
    for &(over, job) in outcomes[1].1.furthest.iter().take(10) {
        let gib = |bytes: u64| bytes as f64 / GIB as f64;
        println!(
            "- {}: {:.1} GiB reserved of {:.1} declared, held {:.1} more",
            jobs[job].kind,
            gib(outcomes[1].0.hold[job]),
            gib(jobs[job].declared),
            gib(over)
        );
    }

    println!("\n## Bars\n\n| Bar | Numbers | |\n|---|---|---|");
    let total = |waits: &[u64]| hours(waits.iter().copied());
    let miss = |real: f64, old: f64| (old - real).abs() / real;
    let missed = miss(total(&real), total(&old));
    let mut heaviest: Vec<_> = by_day.iter().collect();
    heaviest.sort_by_key(|(_, sums)| std::cmp::Reverse(sums[0]));
    let heaviest = &heaviest[..heaviest.len().min(2)];
    verdict(
        "old rules' total within 20 % of the real",
        missed <= 0.2,
        format!("{:.1} %", missed * 100.0),
    );
    for (day, sums) in heaviest {
        let missed = miss(sums[0] as f64, sums[1] as f64);
        verdict(
            &format!("the same on {}", day_name(**day)),
            missed <= 0.2,
            format!("{:.1} %", missed * 100.0),
        );
    }
    let pairs: Vec<(bool, bool)> = real
        .iter()
        .zip(&old)
        .map(|(&real, &old)| (real > WAITED_MS, old > WAITED_MS))
        .collect();
    let agree = |of: &dyn Fn(&&(bool, bool)) -> bool| {
        let among: Vec<_> = pairs.iter().filter(of).collect();
        among.iter().filter(|(a, b)| a == b).count() as f64 / among.len().max(1) as f64
    };
    let (all, waited) = (agree(&|_| true), agree(&|pair| pair.0));
    verdict(
        "85 % agree on waiting",
        all >= 0.85,
        format!("{:.1} %", all * 100.0),
    );
    verdict(
        "70 % agree of those that really waited",
        waited >= 0.7,
        format!("{:.1} %", waited * 100.0),
    );
    let (old_safety, new_safety) = (&outcomes[0].1, &outcomes[1].1);
    verdict(
        "Host never passes the pool",
        new_safety.pool.times == 0,
        format!("{} times", new_safety.pool.times),
    );
    verdict(
        "Host under the WSL floor no more than the old rules",
        new_safety.floor.times <= old_safety.floor.times
            && new_safety.floor.samples <= old_safety.floor.samples,
        format!(
            "{} and {} times",
            new_safety.floor.times, old_safety.floor.times
        ),
    );
    let saved = |old: f64, new: f64| (old - new) / old;
    let gain = saved(total(&old), total(&new));
    verdict(
        "Host's total 25 % under, and by more than the replay's miss",
        gain >= 0.25 && gain > missed,
        format!("{:.1} %", gain * 100.0),
    );
    let part = |waits: &[u64], part| at_part(waits, part);
    verdict(
        "90th percentile not higher",
        part(&new, 0.9) <= part(&old, 0.9),
        format!("{:.1} and {:.1} s", part(&new, 0.9), part(&old, 0.9)),
    );
    verdict(
        "longest at most 10 % longer",
        part(&new, 1.0) <= 1.1 * part(&old, 1.0),
        format!("{:.0} and {:.0} s", part(&new, 1.0), part(&old, 1.0)),
    );
    let without = |out: &[u64]| {
        let kept = by_day.iter().filter(|(day, _)| !out.contains(day));
        let (old, new) = kept.fold((0, 0), |(old, new), (_, s)| (old + s[1], new + s[2]));
        saved(old as f64, new as f64)
    };
    let least = by_day.keys().map(|day| (without(&[*day]), *day));
    let (least, day) = least
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .context("no days in the record")?;
    verdict(
        "15 % with any one day left out",
        least >= 0.15,
        format!("{:.1} % without {}", least * 100.0, day_name(day)),
    );
    for (share, old) in &ends {
        let missed = miss(total(&real), total(old));
        let gain = saved(total(old), total(&new));
        verdict(
            &format!("the gain against the old rules at {share}"),
            gain >= 0.25 && gain > missed,
            format!("{:.1} %, a miss of {:.1} %", gain * 100.0, missed * 100.0),
        );
        for (day, sums) in heaviest {
            let on_day = jobs
                .iter()
                .zip(old)
                .filter(|(job, _)| crate::report::day(job) == **day);
            let old: u64 = on_day.map(|(_, wait)| wait).sum();
            let missed = miss(sums[0] as f64, old as f64);
            println!(
                "| miss at {share} on {} | {:.1} % | not barred |",
                day_name(**day),
                missed * 100.0
            );
        }
    }
    let both: Vec<u64> = heaviest.iter().map(|(day, _)| **day).collect();
    println!(
        "| without both heaviest days | {:.1} % | not barred |",
        without(&both) * 100.0
    );

    println!("\n## Turned away by Host\n");
    for (job, at, why) in &outcomes[1].0.refused {
        let job = &jobs[*job];
        println!(
            "- {} asked {:.1} GiB ({}) on {}, after {:.0} s: {why}",
            job.kind,
            job.declared as f64 / GIB as f64,
            job.claim,
            day_name((job.asked_at + UTC_OFFSET_MS) / DAY_MS),
            (at - job.asked_at) as f64 / 1000.0
        );
    }
    longer(jobs, &old, &new);
    why_no_estimates(jobs, machine, settings);
    for load in loads {
        made_up(jobs, machine, settings, load, &both)?;
    }
    println!(
        "\n## Each job\n\nclaim\tasked at\treally ms\told rules ms\tHost ms\tHost reserved\tdeclared"
    );
    for (index, job) in jobs.iter().enumerate() {
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}",
            job.claim,
            job.asked_at,
            real[index],
            old[index],
            new[index],
            outcomes[1].0.hold[index],
            job.declared
        );
    }
    Ok(())
}

/// What makes Host's rule slower when every job reserves what it declared:
/// the same runs without card jobs, and with no room kept for old requests.
fn why_no_estimates(jobs: &[Job], machine: &Machine, settings: &Settings) {
    let builds: Vec<Job> = jobs.iter().filter(|j| j.card.is_none()).cloned().collect();
    let never = &Settings {
        front_after_ms: u64::MAX,
        ..settings.clone()
    };
    let declared = Rule::Host(Estimate::Declared);
    let host = Rule::Host(Estimate::LastTen);
    // Between two minute lines WSL's free memory is guessed: real jobs
    // caught short highs that the guess leaves out.
    let lower = |by: u64| Settings {
        wsl_floor: settings.wsl_floor - by,
        ..settings.clone()
    };
    let (half, whole) = (&lower(GIB / 2), &lower(GIB));
    // Two jobs of 8 GiB miss the pool by what ended ones left in it.
    let larger = &Settings {
        pool: settings.pool + GIB / 4,
        ..settings.clone()
    };
    let both = &Settings {
        pool: larger.pool,
        ..half.clone()
    };
    let all = Rule::Host(Estimate::All);
    println!("\n## What the front does, and the pool\n");
    println!(
        "| Run | Total h | Without card jobs h | Median s | p90 s | p99 s | Longest s | Over 5 s | Refused |"
    );
    println!("|---|---|---|---|---|---|---|---|---|");
    for (name, jobs, settings, rule) in [
        ("no card jobs: old rules", &builds[..], settings, OLD),
        (
            "no card jobs: Host, no estimates",
            &builds,
            settings,
            declared,
        ),
        ("no card jobs: Host", &builds, settings, host),
        ("no room kept: old rules", jobs, never, OLD),
        ("no room kept: Host, no estimates", jobs, never, declared),
        ("no room kept: Host", jobs, never, host),
        ("WSL floor 0.5 GiB lower: old rules", jobs, half, OLD),
        ("WSL floor 0.5 GiB lower: Host", jobs, half, host),
        (
            "WSL floor 0.5 GiB lower: Host, all earlier",
            jobs,
            half,
            all,
        ),
        ("WSL floor 1 GiB lower: old rules", jobs, whole, OLD),
        ("WSL floor 1 GiB lower: Host", jobs, whole, host),
        ("WSL floor 1 GiB lower: Host, all earlier", jobs, whole, all),
        ("pool 256 MiB larger: old rules", jobs, larger, OLD),
        ("pool 256 MiB larger: Host", jobs, larger, host),
        ("pool 256 MiB larger: Host, all earlier", jobs, larger, all),
        ("both, floor 0.5 GiB: old rules", jobs, both, OLD),
        ("both, floor 0.5 GiB: Host", jobs, both, host),
        ("both, floor 0.5 GiB: Host, all earlier", jobs, both, all),
    ] {
        let outcome = replay(jobs, machine, settings, rule);
        row(
            name,
            jobs,
            &waits(jobs, &outcome, None),
            outcome.refused.len(),
        );
    }
}

fn longer(jobs: &[Job], old: &[u64], new: &[u64]) {
    println!("\n## Jobs that wait longest under Host\n");
    let mut worst: Vec<usize> = (0..jobs.len()).collect();
    worst.sort_by_key(|&job| std::cmp::Reverse(new[job]));
    for &job in worst.iter().take(10) {
        println!(
            "- {} asked {:.1} GiB: {:.0} s, {:.0} under the old rules",
            jobs[job].kind,
            jobs[job].declared as f64 / GIB as f64,
            new[job] as f64 / 1000.0,
            old[job] as f64 / 1000.0
        );
    }
    let later = old
        .iter()
        .zip(new)
        .filter(|(old, new)| **new > **old + WAITED_MS);
    println!(
        "- {} jobs wait over 5 s longer than under the old rules",
        later.count()
    );
}

/// A model's load from its own samples of another day, asked for once an
/// hour on each of `days`, each time alone beside the jobs that ran.
fn made_up(
    jobs: &[Job],
    machine: &Machine,
    settings: &Settings,
    load: &str,
    days: &[u64],
) -> Result<()> {
    let mut parts = load.split(',');
    let file = parts.next().unwrap_or(load);
    let mut gib = || -> Result<u64> {
        let number = parts
            .next()
            .context("a load is <file>,<holds GiB>,<touches GiB>")?;
        Ok((number.parse::<f64>()? * GIB as f64) as u64)
    };
    let (hold, touches) = (gib()?, gib()?);
    let text = std::fs::read_to_string(file).with_context(|| file.to_owned())?;
    let mut samples = Vec::new();
    for line in text
        .lines()
        .filter(|l| l.starts_with(|c: char| c.is_ascii_digit()))
    {
        let numbers: Vec<u64> = line
            .split('\t')
            .take(8)
            .map(|n| n.parse::<f64>().map(|n| n as u64))
            .collect::<Result<_, _>>()?;
        samples.push(Sample {
            after_ms: numbers[0] * 1000,
            hard: numbers[2] + numbers[6],
            swap: 0,
            mapped: numbers[7],
            cache: numbers[3].saturating_sub(numbers[6] + numbers[7]),
        });
    }
    let model = Job {
        claim: "made up".into(),
        kind: load.to_owned(),
        asked_at: 0,
        ran_ms: samples.last().map_or(0, |s| s.after_ms),
        declared: settings.pool,
        windows: 0,
        takes_slot: false,
        gives_up_after_ms: Some(900_000),
        card: None,
        user_waits: false,
        memory_after_ms: 0,
        samples,
        memory_peak: touches,
        hit_ceiling: false,
        was_killed_for_memory: false,
        real_card_wait_ms: 0,
        real_memory_wait_ms: 0,
        left_at: None,
        stated: Some((hold, touches)),
    };
    println!("\n## Made up: {load}\n");
    println!(
        "Stated to hold {:.1} GiB and touch {:.1}; the old rules reserve all it declares. Once an hour on the two heaviest days.\n",
        hold as f64 / GIB as f64,
        touches as f64 / GIB as f64
    );
    println!(
        "| Rule | Started | Turned away | Total wait h | Times over the pool | Others' extra wait h |"
    );
    println!("|---|---|---|---|---|---|");
    for (name, rule, declared) in [
        ("old rules, 16 GiB declared", OLD, 16 * GIB),
        ("old rules, 11 GiB declared", OLD, 11 * GIB),
        ("Host", Rule::Host(Estimate::LastTen), 16 * GIB),
    ] {
        let model = &Job {
            declared,
            ..model.clone()
        };
        let hours_asked = days
            .iter()
            .flat_map(|day| (0..24).map(move |h| day * DAY_MS - UTC_OFFSET_MS + h * 3_600_000));
        let results: Vec<[f64; 5]> = std::thread::scope(|threads| {
            let running: Vec<_> = hours_asked
                .map(|at| {
                    threads.spawn(move || one_made_up(jobs, machine, settings, model, rule, at))
                })
                .collect();
            running.into_iter().map(|run| run.join().unwrap()).collect()
        });
        let sum = |column: usize| results.iter().map(|r| r[column]).sum::<f64>();
        println!(
            "| {name} | {} | {} | {:.2} | {} | {:.2} |",
            sum(0),
            sum(1),
            sum(2) / HOUR,
            sum(3),
            sum(4) / HOUR
        );
    }
    Ok(())
}

/// Started, turned away, waited, times over the pool more than without it,
/// and the wait it adds to the others.
fn one_made_up(
    jobs: &[Job],
    machine: &Machine,
    settings: &Settings,
    model: &Job,
    rule: Rule,
    at: u64,
) -> [f64; 5] {
    let around = at - 6 * 3_600_000..at + 6 * 3_600_000;
    let near = jobs.iter().filter(|job| around.contains(&job.asked_at));
    let without: Vec<Job> = near.cloned().collect();
    let mut with = without.clone();
    let place = with.partition_point(|job| job.asked_at <= at);
    with.insert(
        place,
        Job {
            asked_at: at,
            ..model.clone()
        },
    );
    let before = replay(&without, machine, settings, rule);
    let after = replay(&with, machine, settings, rule);
    let over = |jobs: &[Job], outcome: &Outcome| {
        safety(jobs, machine, settings, outcome).pool.times as f64
    };
    let waited: HashMap<&str, u64> = without
        .iter()
        .zip(waits(&without, &before, None))
        .map(|(job, wait)| (job.claim.as_str(), wait))
        .collect();
    let after_waits = waits(&with, &after, None);
    let mut extra = 0.0;
    for (job, wait) in with.iter().zip(&after_waits) {
        if let Some(before) = waited.get(job.claim.as_str()) {
            extra += *wait as f64 - *before as f64;
        }
    }
    let started = after.started[place].is_some();
    [
        f64::from(u8::from(started)),
        f64::from(u8::from(!started)),
        after_waits[place] as f64,
        over(&with, &after) - over(&without, &before),
        extra,
    ]
}
