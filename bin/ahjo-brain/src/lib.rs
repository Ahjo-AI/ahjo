//! Ahjo Brain: the company brain as a night sky, a search that moves you
//! through it and a reader beside it, in its own window.
//!
//! The pages and links come straight from the brain's Markdown files (they
//! are the brain); ranked search comes from Context Citadel.

mod app;
mod arrange;
mod camera;
mod citadel;
mod corpus;
mod editor;
mod front;
mod history;
mod inbox;
mod mirror;
mod paint;
mod reader;
mod sky;
mod source;
mod swarm;
mod tokens;

use ahjo_app_kit::settings_file::{self, SettingsFile};
use ahjo_app_kit::theme::{Direction, FONT_FILES, Theme};
use app::{Bench, Start};
use gpui::App;
use std::borrow::Cow;

const USAGE: &str = "ahjo-brain [--brain <folder>] [--citadel <url>] [--from <another machine's node url>] [--theme <theme, as app.json names it>] [--search <words>] [--open <page>] [--bench <seconds>] [--where]";

fn value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

pub fn run() {
    let launched = std::time::Instant::now();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return;
    }
    let (path, moved) = source::settings_path_moved();
    if args.iter().any(|a| a == "--where") {
        // Read only: a file that does not read is left where it is.
        let settings = path
            .as_deref()
            .and_then(|p| settings_file::read::<source::Settings>(p).ok().flatten())
            .map(|(s, _)| s)
            .unwrap_or_default();
        let here = source::find(&args, &settings);
        let place = match source::asked_from(&args, &settings) {
            Some(remote) => here.reading(remote),
            None => here,
        };
        std::process::exit(tell_where(&place));
    }
    let bench = value(&args, "--bench").map(|s| match s.parse::<f32>() {
        Ok(s) => Bench::new(s, launched),
        Err(_) => {
            eprintln!("--bench takes seconds: {USAGE}");
            std::process::exit(2);
        }
    });
    let flag = match value(&args, "--theme") {
        Some(key) => match Direction::from_key(&key) {
            Some(d) => Some(d),
            None => {
                eprintln!("no theme called {key}: {USAGE}");
                std::process::exit(2);
            }
        },
        None => None,
    };
    ahjo_app_kit::app_log::install(
        "ahjo-brain",
        path.as_ref().map(|p| p.with_file_name("brain.log")),
    );
    let (settings, notice) = SettingsFile::<source::Settings>::load(path);
    let notice = moved.or(notice);
    // The theme: as asked, else as chosen here, else as chosen in Ahjo Swarm.
    let direction = flag.or_else(|| Direction::from_key(&settings.theme));
    let start = Start {
        place: source::find(&args, &settings),
        from: source::asked_from(&args, &settings),
        settings: (settings, notice),
        query: value(&args, "--search"),
        open: value(&args, "--open"),
        bench,
    };
    gpui_platform::application().run(move |cx: &mut App| {
        let fonts = FONT_FILES.iter().map(|f| Cow::Borrowed(*f)).collect();
        if let Err(e) = cx.text_system().add_fonts(fonts) {
            panic!("the bundled fonts did not load: {e}");
        }
        let theme = match direction {
            Some(d) => Theme::new(d),
            None => {
                let (theme, notice) = ahjo_app_kit::theme::chosen();
                if let Some(notice) = notice {
                    eprintln!("ahjo-brain: {notice}");
                }
                theme
            }
        };
        cx.set_global(theme);
        ahjo_app_kit::widgets::field::bind_keys(cx);
        app::open_window(start, cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
    });
}

/// `--where`: where this launch finds the brain, its search and its cache,
/// and how long reading the brain takes from here, without a window.
fn tell_where(place: &source::Where) -> i32 {
    println!("search: {}", place.citadel);
    match &place.cache {
        Some(c) => println!("cache:  {}", c.display()),
        None => println!("cache:  none"),
    }
    let Some(root) = &place.brain else {
        println!("brain:  not found; give --brain <folder>, BRAIN_ROOT, or brain in brain.json");
        return 1;
    };
    println!("brain:  {}", root.display());
    if let Some(remote) = &place.from {
        println!("from:   {} ({})", remote.name, remote.url);
        match mirror::sync(&remote.url, place.cache.as_deref().unwrap_or(root)) {
            Ok(s) => println!("copied: {} pages, {} gone", s.fetched, s.removed),
            Err(e) => {
                println!("copied: failed: {e}");
                return 1;
            }
        }
    }
    let kept = place
        .cache
        .as_ref()
        .map(|c| source::load(c, root))
        .unwrap_or_default();
    let started = std::time::Instant::now();
    match corpus::scan(root, &kept.entries) {
        Ok(entries) => {
            println!(
                "read:   {} pages in {:.1} s ({} cached before)",
                entries.len(),
                started.elapsed().as_secs_f32(),
                kept.entries.len()
            );
            let started = std::time::Instant::now();
            match history::read(root) {
                Ok(h) => println!(
                    "history: {} days worked on, read in {:.1} s",
                    h.days.len(),
                    started.elapsed().as_secs_f32()
                ),
                Err(e) => println!("history: {e}"),
            }
            0
        }
        Err(e) => {
            println!("read:   failed: {e}");
            1
        }
    }
}
