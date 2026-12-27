//! Ahjo Brain: the company brain as a night sky, a search that moves you
//! through it and a reader beside it, in its own window.
//!
//! The pages are the brain's, which one server holds ([`brain`]).

mod app;
mod arrange;
mod brain;
mod camera;
mod corpus;
mod editor;
mod front;
mod history;
mod inbox;
mod paint;
mod reader;
mod sky;
mod source;
mod swarm;
mod tokens;

use ahjo_app_kit::link::server;
use ahjo_app_kit::settings_file::{self, SettingsFile};
use ahjo_app_kit::theme::{Direction, FONT_FILES, Theme};
use app::{Bench, Start};
use gpui::App;
use std::borrow::Cow;

const USAGE: &str = "ahjo-brain [--profile <name>] [--from <the url of another machine's Ahjo Brain or node>] [--theme <theme, as app.json names it>] [--search <words>] [--open <page>] [--bench <seconds>] [--where]";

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
    let source::Launch {
        profile,
        settings: path,
        cache,
        refused,
        notice: moved,
    } = source::Launch::read(&args);
    if args.iter().any(|a| a == "--where") {
        if let Some(e) = moved.as_ref().filter(|_| refused) {
            eprintln!("{}: {USAGE}", e.message);
            std::process::exit(2);
        }
        // Read only: a file that does not read is left where it is.
        let settings = path
            .as_deref()
            .and_then(|p| settings_file::read::<source::Settings>(p).ok().flatten())
            .map(|(s, _)| s)
            .unwrap_or_default();
        std::process::exit(tell_where(
            source::asked_from(&args, &settings, &profile),
            cache.as_deref(),
        ));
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
    ahjo_app_kit::screen::require("ahjo-brain");
    ahjo_app_kit::app_log::install(
        "ahjo-brain",
        path.as_ref().map(|p| p.with_file_name("brain.log")),
    );
    let (settings, notice) = SettingsFile::<source::Settings>::load(path);
    let notice = moved.or(notice);
    // The theme: as asked, else as chosen here, else as chosen in Ahjo Swarm.
    let direction = flag.or_else(|| Direction::from_key(&settings.theme));
    let node = swarm::node();
    // Named as Swarm names it, when Swarm knows it.
    let from = source::asked_from(&args, &settings, &profile).map(|asked| {
        let mut known = swarm::nodes().into_iter();
        known.find(|it| it.url == asked.url).unwrap_or(asked)
    });
    let start = Start {
        profile,
        brain: brain::Brain::new(from, &node, cache.as_deref()),
        cache,
        node,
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

/// `--where`: where this launch finds the brain and keeps what it read, and
/// how long reading it all takes from here, without a window.
fn tell_where(from: Option<brain::Remote>, cache: Option<&std::path::Path>) -> i32 {
    let brain = brain::Brain::new(from, &swarm::node(), cache);
    match brain.folder() {
        Some(folder) => println!("cache:  {}", folder.display()),
        None => println!("cache:  none"),
    }
    let started = std::time::Instant::now();
    let read = server::runtime().block_on(brain.refresh(None));
    println!("brain:  {}", brain.served());
    match read {
        Ok((pages, _)) => {
            let pages = pages.map_or(0, |pages| pages.all.len());
            let took = started.elapsed().as_secs_f32();
            println!("read:   {pages} pages in {took:.1} s");
            0
        }
        Err(e) => {
            println!("read:   failed: {}", e.message);
            1
        }
    }
}
