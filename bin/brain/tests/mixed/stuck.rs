//! What is there while nothing goes on: what each writer last heard, what
//! lies beside Git's index, and which programs run in the test's folder and
//! hold what of it.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::super::{Home, Serving, ran};

/// What each writer asked last and has heard.
pub struct Heard(Mutex<Vec<Writer>>);

struct Writer {
    asked: Instant,
    /// None while no answer has come.
    took: Option<Duration>,
    said: String,
}

impl Heard {
    pub fn of(writers: usize) -> Heard {
        let none = || Writer {
            asked: Instant::now(),
            took: None,
            said: "nothing yet".into(),
        };
        Heard(Mutex::new((0..writers).map(|_| none()).collect()))
    }

    pub fn asks(&self, who: usize) {
        let writer = &mut self.0.lock().unwrap()[who];
        (writer.asked, writer.took) = (Instant::now(), None);
    }

    pub fn hears(&self, who: usize, code: i32, err: &str) {
        let writer = &mut self.0.lock().unwrap()[who];
        writer.took = Some(writer.asked.elapsed());
        writer.said = format!("{code} {}", err.trim());
    }
}

/// Everything that may tell why nothing is committed.
pub fn told(home: &Home, serving: &mut Serving, heard: &Heard) -> String {
    let mut told = String::from("\nthe writers, by what they asked last and heard last:\n");
    for (who, writer) in heard.0.lock().unwrap().iter().enumerate() {
        let how = match writer.took {
            Some(took) => format!("answered in {took:.1?}"),
            None => format!("waits since {:.1?}", writer.asked.elapsed()),
        };
        let _ = writeln!(told, "  {who}: {how}; heard: {}", writer.said);
    }
    let asked = Instant::now();
    let (_, err, code) = home.run(&["map"]);
    let _ = writeln!(told, "brain map: {code} {err} in {:.1?}", asked.elapsed());
    let server = serving.0.id();
    let ended = serving.0.try_wait();
    let _ = writeln!(told, "the server {server}: ended {ended:?}, and said:");
    let said = std::fs::read_to_string(home.dir.path().join("server-said"));
    told.push_str(&said.unwrap_or_else(|error| error.to_string()));

    let git = home.pages().join(".git");
    let mut list = std::process::Command::new("ls");
    list.args(["-lAi", "--time-style=full-iso"]);
    list.args([&git, &git.join("ahjo-brain"), &git.join("objects/pack")]);
    let _ = writeln!(told, "now {:?}", now());
    told.push_str(&ran(list).0);
    for name in ["ahjo-brain/journal", "gc.pid", "gc.log"] {
        if let Ok(text) = std::fs::read_to_string(git.join(name)) {
            let _ = writeln!(told, "{name}: {text}");
        }
    }
    let _ = writeln!(told, "locks:");
    told.push_str(&std::fs::read_to_string("/proc/locks").unwrap_or_default());
    programs(home.dir.path(), server, &mut told);
    told
}

fn now() -> std::time::Duration {
    std::time::UNIX_EPOCH.elapsed().unwrap_or_default()
}

/// Each program that works in `folder` or has a file of it open.
fn programs(folder: &Path, server: u32, told: &mut String) {
    let read = |file: std::path::PathBuf| {
        String::from_utf8_lossy(&std::fs::read(file).unwrap_or_default()).replace('\0', " ")
    };
    for program in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let name = program.file_name().to_string_lossy().into_owned();
        let Ok(number) = name.parse::<u32>() else {
            continue;
        };
        let at = program.path();
        let is_in = std::fs::read_link(at.join("cwd")).is_ok_and(|cwd| cwd.starts_with(folder));
        let open: Vec<String> = (std::fs::read_dir(at.join("fd")).into_iter().flatten())
            .flatten()
            .filter_map(|file| {
                let to = std::fs::read_link(file.path()).ok()?;
                let inside = to.strip_prefix(folder).ok()?.display().to_string();
                Some(format!("{}={inside}", file.file_name().to_string_lossy()))
            })
            .collect();
        if !is_in && open.is_empty() && number != server {
            continue;
        }
        let stat = read(at.join("stat"));
        let stat = stat.rsplit(") ").next().unwrap_or_default();
        let stat: Vec<&str> = stat.split(' ').take(2).collect();
        let line = read(at.join("cmdline"));
        let _ = writeln!(told, "program {number} {stat:?} {line}\n  open: {open:?}");
        for task in std::fs::read_dir(at.join("task")).into_iter().flatten() {
            let Ok(task) = task else { continue };
            let of = |what: &str| read(task.path().join(what)).trim().to_owned();
            let state = of("stat");
            let state = state.rsplit(") ").next().and_then(|rest| rest.get(..1));
            let _ = writeln!(
                told,
                "  {} {} {} {}",
                of("comm"),
                state.unwrap_or("?"),
                of("wchan"),
                of("syscall")
            );
        }
    }
}
