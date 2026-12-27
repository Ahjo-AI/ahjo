//! Many at once, with the server killed under them: twenty processes write,
//! Git commits from outside, others search. Whatever was said to be
//! committed is, and what the server worked out is what one that starts from
//! nothing works out.
#![cfg(unix)]

use std::collections::{BTreeMap, HashSet};
use std::io::{PipeReader, PipeWriter, Read, pipe};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

use super::limits::made::{Dice, word};
use super::{Home, limits, ran};

const WRITERS: usize = 20;
const KILLS: usize = 8;
const PAGES: usize = 1500;

/// The texts said to be committed, by path, the last one last.
type Said = Mutex<BTreeMap<String, Vec<String>>>;

fn text(who: &str, times: usize) -> String {
    let mut text =
        format!("---\nkind: note\nsummary: \"By {who}\"\n---\n# {who}\n\nSee [[p{times}]].\n");
    for at in 0..=times {
        text.push_str(&format!("\nline{at}{who}\n"));
    }
    text
}

/// Ends them all, also when one of them fails.
struct Ends<'a>(&'a AtomicBool);

impl Drop for Ends<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// What each writer heard last, or that it waits for an answer.
type Heard = Mutex<BTreeMap<usize, String>>;

/// Why nothing goes on: whether the writers wait or are refused, and what
/// the server says (ahjo-avt4).
fn told(home: &Home, heard: &Heard) -> String {
    let server = std::fs::read_to_string(home.dir.path().join("server-said"));
    format!("{:#?}\n{}", heard.lock().unwrap(), server.unwrap())
}

/// Knows when every Git that was started has ended. After a commit Git packs
/// what is loose, and nobody waits for that: not the server, and not a person's
/// commit. A killed server leaves it at work.
struct Gits(PipeReader, PipeWriter);

impl Gits {
    fn new() -> Gits {
        let (ends, held) = pipe().unwrap();
        Gits(ends, held)
    }

    /// `command`, holding the pipe open for as long as it or any process
    /// that came of it lives.
    fn holding(&self, command: &Command) -> Command {
        let mut held = Command::new("sh");
        held.args(["-c", r#"exec "$@" 9>&1 >/dev/null"#, "sh"])
            .arg(command.get_program())
            .args(command.get_args())
            .env_clear();
        for (name, value) in command.get_envs() {
            if let Some(value) = value {
                held.env(name, value);
            }
        }
        if let Some(dir) = command.get_current_dir() {
            held.current_dir(dir);
        }
        held.stdout(self.1.try_clone().unwrap());
        held
    }

    /// Returns once they all have ended.
    fn ended(self) {
        let Gits(mut ends, held) = self;
        drop(held);
        ends.read_to_end(&mut Vec::new()).unwrap();
    }
}

/// How long one waits who found the server away.
const AWAY: Duration = Duration::from_millis(20);

/// Killed before what was asked came, as it came, or while it was done; or
/// another test's server has its port meanwhile, and says it is not this one.
fn is_away(home: &Home, err: &str) -> bool {
    let others = [
        format!(", not brain/{}", home.name),
        format!("is not Ahjo Brain \"{}\"", home.name),
    ];
    let away = ["is not running", "does not answer at", "broke off"];
    (away.into_iter())
        .chain(others.iter().map(String::as_str))
        .any(|why| err.contains(why))
}

/// Writes its own page over and over through the command.
fn writes(home: &Home, who: usize, said: &Said, heard: &Heard, is_over: &AtomicBool) {
    let (name, path) = (format!("writer{who}"), format!("notes/writers/w{who}.md"));
    let file = home.dir.path().join(format!("given{who}"));
    let _ends = Ends(is_over);
    let mut times = 0;
    while !is_over.load(Ordering::Relaxed) {
        let text = text(&name, times);
        std::fs::write(&file, &text).unwrap();
        let given = file.to_str().unwrap();
        let how = match home.pages().join(&path).exists() {
            true => "--replace",
            false => "--new",
        };
        let args = ["write", &path, "-m", "a write", how, "--file", given];
        // One that failed may have been done all the same. Only what was
        // said to be done counts.
        let hears = |what: &str| heard.lock().unwrap().insert(who, what.into());
        hears("waits");
        let (_, err, code) = home.run(&args);
        hears(&format!("{code} {err}"));
        if code == 0 {
            said.lock()
                .unwrap()
                .entry(path.clone())
                .or_default()
                .push(text);
        } else {
            // On a slow machine the turn may not come within its wait.
            let is_busy = err.contains("still under way; try again");
            assert!(is_away(home, &err) || is_busy, "{err}");
            std::thread::sleep(AWAY);
        }
        times += 1;
    }
}

const OUTSIDE: &str = "notes/writers/outside.md";

/// How many commits the server has said to be done, and to how many writers.
fn served(said: &Said) -> (usize, usize) {
    let said = said.lock().unwrap();
    let served = said.iter().filter(|(path, _)| *path != OUTSIDE);
    served.fold((0, 0), |(done, who), (_, texts)| {
        (done + texts.len(), who + 1)
    })
}

/// Commits a page of its own with Git, as a person beside the server does.
fn commits(home: &Home, gits: &Gits, said: &Said, is_over: &AtomicBool) {
    let path = OUTSIDE;
    let _ends = Ends(is_over);
    let mut times = 0;
    while !is_over.load(Ordering::Relaxed) {
        let text = text("outside", times);
        home.write(path, &text);
        let git = |args: &[&str]| {
            let mut git = Command::new("git");
            git.arg("-C").arg(home.pages()).args(args);
            git.env("PATH", std::env::var_os("PATH").unwrap());
            git.env("GIT_CONFIG_GLOBAL", home.dir.path().join("none"));
            git.env("GIT_CONFIG_NOSYSTEM", "1");
            ran(gits.holding(&git)).2 == 0
        };
        // Refused while the server has the repository.
        if git(&["add", path]) && git(&["commit", "-q", "-m", "outside", "--", path]) {
            said.lock()
                .unwrap()
                .entry(path.into())
                .or_default()
                .push(text);
        }
        times += 1;
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn searches(home: &Home, is_over: &AtomicBool) {
    let _ends = Ends(is_over);
    let mut dice = Dice::new();
    while !is_over.load(Ordering::Relaxed) {
        let words = format!("{} {}", word(dice.below(300)), word(dice.below(3000)));
        let (_, err, code) = home.run(&["search", &words]);
        // It says nothing when no page matches.
        let is_answered = code == 0 || err.is_empty();
        // How long an answer may take is for the limits to test: a busy
        // machine may be slow here.
        let is_slow = err.contains("did not answer within");
        assert!(is_answered || is_slow || is_away(home, &err), "{err}");
        if !is_answered {
            std::thread::sleep(AWAY);
        }
    }
}

/// All the server knows of the pages, and what it finds.
fn known(home: &Home) -> Vec<Value> {
    let started = Instant::now();
    while !home.json(&["search", "zzqx"])["partial"].is_null() {
        assert!(started.elapsed() < super::PATIENCE);
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut known = vec![
        json!(home.brain(&["map"])),
        json!(home.run(&["check"]).0),
        home.json(&["entity"]),
    ];
    let mut dice = Dice::new();
    for at in 0..60 {
        let words = match at % 3 {
            0 => format!("line{}writer{}", at / 3, at % WRITERS),
            1 => word(dice.below(300)),
            _ => format!("{} {}", word(dice.below(300)), word(dice.below(5000))),
        };
        known.push(home.json(&["search", &words, "--limit", "50"]));
    }
    for who in 0..WRITERS {
        known.push(home.json(&["show", &format!("w{who}")]));
    }
    known
}

#[test]
fn many_write_while_the_server_is_killed_and_nothing_said_to_be_done_is_lost() {
    let home = Home::new();
    limits::made::brain(&home.pages(), PAGES, 600);
    home.git(&["init", "-q", "-b", "main"]);
    home.git(&["config", "user.name", "Robin"]);
    home.git(&["config", "user.email", "robin@example.invalid"]);
    home.git(&["add", "-A"]);
    home.git(&["commit", "-q", "-m", "first"]);

    // The index holds none of them for sure when they were written just
    // before it read them, and the next server reads them all again. How fast
    // the machine is must not say whether that is so here (ahjo-avt4).
    for file in home.git(&["ls-files", "*.md"]).lines() {
        let file = std::fs::File::options()
            .write(true)
            .open(home.pages().join(file));
        file.unwrap().set_modified(SystemTime::now()).unwrap();
    }

    let (said, is_over, gits) = (Said::default(), AtomicBool::new(false), Gits::new());
    let serve_at_once = || home.serve_by(gits.holding(&home.command(&["serve"])));
    let heard = Heard::default();
    std::thread::scope(|all| {
        for who in 0..WRITERS {
            let (home, said, heard, is_over) = (&home, &said, &heard, &is_over);
            all.spawn(move || writes(home, who, said, heard, is_over));
        }
        all.spawn(|| commits(&home, &gits, &said, &is_over));
        all.spawn(|| searches(&home, &is_over));
        let _ends = Ends(&is_over);
        let mut dice = Dice::new();
        for _ in 0..KILLS {
            let before = served(&said).0;
            let serving = serve_at_once();
            // Killed at any moment of its work, once it does some.
            let started = Instant::now();
            while served(&said).0 < before + 5 {
                assert!(
                    started.elapsed() < super::PATIENCE,
                    "too little is committed: {}",
                    told(&home, &heard)
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_millis(dice.below(400) as u64));
            drop(serving);
        }
        // The last one lives until each has had its turn.
        let _serving = serve_at_once();
        let started = Instant::now();
        while served(&said).1 < WRITERS {
            assert!(
                started.elapsed() < super::PATIENCE,
                "some never committed: {}",
                told(&home, &heard)
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    let said = said.into_inner().unwrap();
    println!(
        "{} commits said to be done",
        said.values().map(Vec::len).sum::<usize>()
    );
    assert_eq!(said.len(), WRITERS + 1, "each of them committed something");
    // fsck lists the loose objects of a folder and then reads each: one that is
    // packed in between it calls missing, though it is there (ahjo-pbt8).
    gits.ended();
    home.git(&["fsck", "--strict"]);
    let all = home.git(&["rev-list", "--objects", "HEAD"]);
    let all: HashSet<&str> = all
        .lines()
        .filter_map(|line| line.split(' ').next())
        .collect();
    let file = home.dir.path().join("said");
    for (path, texts) in &said {
        for text in texts {
            std::fs::write(&file, text).unwrap();
            let blob = home.git(&["hash-object", file.to_str().unwrap()]);
            assert!(all.contains(blob.trim()), "{path} lost:\n{text}");
        }
        // What came after the last one that was said may be there, no older.
        let now = home.git(&["show", &format!("HEAD:{path}")]);
        let last = texts.last().unwrap();
        assert!(now.lines().count() >= last.lines().count(), "{path}: {now}");
    }

    let serving = home.serve_at_once();
    let followed = known(&home);
    drop(serving);
    std::fs::remove_dir_all(home.config().join("data/index")).unwrap();
    let _serving = home.serve_at_once();
    for (followed, new) in followed.iter().zip(known(&home)) {
        assert_eq!(*followed, new);
    }
}
