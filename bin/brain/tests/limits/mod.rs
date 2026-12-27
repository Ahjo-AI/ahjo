//! What Ahjo Brain promises of a large brain, measured through its command:
//! each time below holds the start of the command too. Every run of the
//! tests measures 30,000 pages against limits that a busy machine and an
//! unoptimized build keep, and that a step which reads the whole brain
//! again does not. A search and the server's start are measured in steps of
//! the machine, each timed beside them ([`step`]). Before a release the
//! promise itself is measured, at a hundred times the size of the first
//! real brain:
//!
//! ```sh
//! BRAIN_LIMITS=300000 heavy run --memory 8 -- \
//!   cargo nextest run --release -p brain -E 'test(a_large_brain)' --no-capture
//! ```
#![cfg(target_os = "linux")]

pub mod made;

use std::process::Command;
use std::time::{Duration, Instant};

use super::{Home, Serving, holds};
use made::{Dice, path, word};

enum Limit {
    /// All but the slowest one in twenty take at most this.
    Time(Duration),
    /// The median takes at most as long as this many of the machine's steps,
    /// measured beside it ([`step`]).
    Steps(u32),
}

struct Limits {
    pages: usize,
    /// How long a page is, on average.
    bytes: usize,
    word_search: Limit,
    commit: Limit,
    start: Limit,
    map: Duration,
    /// All words indexed, from nothing.
    indexed: Duration,
    /// Somebody's edit of a file is found.
    edit_found: Limit,
    /// The server's memory at its most, in MB.
    memory: u64,
}

const EVERY_RUN: Limits = Limits {
    pages: 30_000,
    bytes: 900,
    // About 1 to 2 were seen, and 3 to 8 with the search made ten times
    // slower.
    word_search: Limit::Steps(3),
    // It waits for the disk, which a busy machine shares: 3.5 s was seen.
    commit: Limit::Time(Duration::from_secs(10)),
    // Some 25 to 45 were seen. To index all words takes some 700.
    start: Limit::Steps(150),
    map: Duration::from_secs(2),
    indexed: Duration::from_secs(180),
    edit_found: Limit::Time(Duration::from_secs(5)),
    // Some 210 were seen.
    memory: 300,
};

const PROMISED: Limits = Limits {
    pages: 300_000,
    bytes: 3600,
    word_search: Limit::Time(Duration::from_millis(100)),
    commit: Limit::Time(Duration::from_millis(1000)),
    start: Limit::Time(Duration::from_millis(2000)),
    map: Duration::from_secs(1),
    indexed: Duration::from_secs(300),
    edit_found: Limit::Time(Duration::from_secs(2)),
    memory: 1000,
};

/// What was measured, told as it goes, and what was over its limit.
#[derive(Default)]
struct Measured {
    over: Vec<String>,
}

impl Measured {
    fn is(&mut self, what: &str, value: Duration, limit: Duration) {
        let line = format!("{what}: {value:.1?}, limit {limit:.0?}");
        println!("{line}");
        if value > limit {
            self.over.push(line);
        }
    }

    /// `steps` are the machine's ([`step`]), taken beside `times`.
    fn are(
        &mut self,
        what: &str,
        mut times: Vec<Duration>,
        limit: &Limit,
        mut steps: Vec<Duration>,
    ) {
        times.sort_unstable();
        steps.sort_unstable();
        let (median, most) = (times[times.len() / 2], times[times.len() - 1]);
        let step = steps[steps.len() / 2];
        let p95 = times[(times.len() * 95).div_ceil(100) - 1];
        let what = format!(
            "{what} (n {}, median {median:.1?}, p95 {p95:.1?}, max {most:.1?}; a step {step:.1?})",
            times.len()
        );
        match limit {
            Limit::Time(limit) => self.is(&format!("{what}, p95"), p95, *limit),
            Limit::Steps(most) => self.is(&format!("{what}, median"), median, step * *most),
        }
    }
}

/// How fast the machine is now: the command's start and end, asking the
/// server nothing, and a fixed piece of work, as a search is some of both.
/// GitHub's machines start a command twice as fast as the one this was
/// written on, and work no faster.
fn step(home: &Home) -> Duration {
    let (work, words) = timed(|| {
        let mut dice = Dice::new();
        let mut counted = std::collections::BTreeMap::new();
        for _ in 0..WORK {
            *counted.entry(word(dice.below(9000))).or_insert(0) += 1;
        }
        counted.len()
    });
    assert!(words > 1);
    let (start, _) = timed(|| home.brain(&["--version"]));
    work + start
}

/// How many words [`step`] counts.
const WORK: usize = 35_000;

fn timed<T>(does: impl FnOnce() -> T) -> (Duration, T) {
    let started = Instant::now();
    let done = does();
    (started.elapsed(), done)
}

/// The server's memory at its most, in MB.
fn memory(serving: &Serving) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{}/status", serving.0.id())).unwrap();
    let line = status.lines().find(|line| line.starts_with("VmHWM:"));
    let kilobytes = line.unwrap().split_whitespace().nth(1).unwrap();
    kilobytes.parse::<u64>().unwrap() / 1000
}

/// What the server has read that was not in the system's memory, in MB.
fn from_disk(serving: &Serving) -> u64 {
    let told = std::fs::read_to_string(format!("/proc/{}/io", serving.0.id())).unwrap();
    let read = told
        .lines()
        .find_map(|line| line.strip_prefix("read_bytes: "));
    read.unwrap().parse::<u64>().unwrap() / 1_000_000
}

/// Asks it to end, as a service manager does, so that it keeps what it has
/// worked out.
fn stop(mut serving: Serving) {
    let ended = Command::new("kill")
        .arg(serving.0.id().to_string())
        .status();
    assert!(ended.unwrap().success());
    assert!(serving.0.wait().unwrap().success());
}

fn found(home: &Home, words: &str) -> bool {
    let found = home.json(&["search", words, "--limit", "1"]);
    !found["found"].as_array().unwrap().is_empty()
}

fn is_partial(home: &Home) -> bool {
    !home.json(&["search", "zzqx"])["partial"].is_null()
}

#[test]
fn a_large_brain_answers_within_its_limits() {
    let limits = match std::env::var("BRAIN_LIMITS").as_deref() {
        Err(_) => EVERY_RUN,
        Ok("300000") => PROMISED,
        Ok(other) => panic!("BRAIN_LIMITS is 300000 or not set, not {other}"),
    };
    let mut measured = Measured::default();
    let home = Home::new();
    let (took, ()) = timed(|| made::brain(&home.pages(), limits.pages, limits.bytes));
    println!("{} pages made in {took:.1?}", limits.pages);
    home.git(&["init", "-q", "-b", "main"]);
    home.git(&["config", "user.name", "Robin"]);
    home.git(&["config", "user.email", "robin@example.invalid"]);
    home.git(&["add", "-A"]);
    home.git(&["commit", "-q", "-m", "first"]);
    // A file read within two seconds of its last write is read again at the
    // next start, as a write in the same tick would not show. On a fast
    // machine that was so of many pages, and the start below was not the one
    // measured.
    std::thread::sleep(Duration::from_millis(2100));

    let started = Instant::now();
    let serving = home.serve_at_once();
    // It answers from what it has, and says that this is not all.
    let mut meanwhile = 0;
    while is_partial(&home) {
        meanwhile += 1;
        assert!(started.elapsed() < 4 * limits.indexed, "never indexed");
        std::thread::sleep(Duration::from_millis(100));
    }
    measured.is("all words indexed", started.elapsed(), limits.indexed);
    println!("{meanwhile} searches answered meanwhile");
    assert!(meanwhile > 0, "no search came before the index was whole");
    // What it works out in the background is kept when it stops.
    std::thread::sleep(Duration::from_secs(2));
    stop(serving);

    let steps = (0..20).map(|_| step(&home)).collect();
    let (took, serving) = timed(|| {
        // A search, as the map of a large brain takes long to send.
        let serving = home.serve_until(home.command(&["serve"]), &["search", &word(100)]);
        assert!(found(&home, &word(100)), "a page that it holds");
        serving
    });
    measured.are(
        "start with most of that index in the system's memory, to a page found",
        vec![took],
        &limits.start,
        steps,
    );
    let partial = &home.json(&["search", "zzqx"])["partial"];
    assert!(partial.is_null(), "pages were read again: {partial}");
    let (took, _) = timed(|| home.brain(&["map"]));
    measured.is("the map of all pages", took, limits.map);

    println!(
        "read from the disk by then: {} MB; load {}",
        from_disk(&serving),
        std::fs::read_to_string("/proc/loadavg").unwrap().trim()
    );

    let mut dice = Dice::new();
    for (what, ranges) in [
        ("three common words", &[100..400, 100..400, 100..400][..]),
        (
            "one common word and two rarer",
            &[100..400, 2000..9000, 2000..9000],
        ),
        (
            "six words",
            &[
                100..400,
                100..400,
                400..2000,
                400..2000,
                2000..9000,
                2000..9000,
            ],
        ),
    ] {
        let asked: Vec<String> = (0..100)
            .map(|_| {
                let words = ranges
                    .iter()
                    .map(|of| word(of.start + dice.below(of.len())));
                words.collect::<Vec<_>>().join(" ")
            })
            .collect();
        let mut steps = Vec::new();
        let times = asked.iter().map(|words| {
            steps.push(step(&home));
            let (took, is_found) = timed(|| found(&home, words));
            assert!(is_found, "{words}");
            took
        });
        let times = times.collect();
        measured.are(what, times, &limits.word_search, steps);
    }

    let mut commits = Vec::new();
    let mut edits = Vec::new();
    let mut steps = Vec::new();
    for at in 0..40 {
        let (page, new) = (path(at * limits.pages / 40), format!("quokka{at}x"));
        steps.push(step(&home));
        let file = home.pages().join(&page);
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, format!("{text}\n{new}\n")).unwrap();
        if at % 2 == 0 {
            let (took, said) = timed(|| home.brain(&["commit", "-m", "a change", &page]));
            holds(&said, &["committed 1 file(s)"]);
            assert!(found(&home, &new), "not found when the commit was done");
            commits.push(took);
        } else {
            let (took, ()) = timed(|| {
                while !found(&home, &new) {
                    std::thread::sleep(Duration::from_millis(10));
                }
            });
            edits.push(took);
        }
    }
    measured.are("commit of one page", commits, &limits.commit, steps.clone());
    measured.are("an edit found", edits, &limits.edit_found, steps);

    println!("read from the disk in all: {} MB", from_disk(&serving));
    let memory = memory(&serving);
    println!("memory at most: {memory} MB, limit {} MB", limits.memory);
    if memory > limits.memory {
        measured.over.push(format!("memory: {memory} MB"));
    }
    assert!(measured.over.is_empty(), "over: {:#?}", measured.over);
}
