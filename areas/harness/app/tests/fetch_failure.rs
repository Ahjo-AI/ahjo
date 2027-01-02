//! A failed checkout fetch must not make installed harnesses look broken.
#![cfg(unix)]
use ahjo_app_kit::link::client::LinkState;
use ahjo_app_shell::Shell;
use ahjo_testkit::app::{Served, Started, bounds, click, serve, until};
use ahjo_testkit::{fresh_dir, node::Node, sessions, tmux::write_script};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

struct Fixture {
    home: PathBuf,
}
/// A node whose skills come from `checkouts`, by their paths in its home.
fn start(checkouts: &[&str]) -> Served<Fixture> {
    let home = fresh_dir("ahjo-harness-fetch-page");
    let bin = home.join("bin");
    let links = home.join(".agents/skills");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&links).unwrap();
    for path in checkouts {
        let (checkout, name) = (home.join(path), path.replace('/', "-"));
        let skill = checkout.join(format!("skills/{name}-skill"));
        std::fs::create_dir_all(checkout.join(".git")).unwrap();
        std::fs::write(checkout.join("commit"), format!("at-{name}")).unwrap();
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            format!("---\nname: {name}-skill\ndescription: Sample\n---\n"),
        )
        .unwrap();
        symlink(&skill, links.join(format!("{name}-skill"))).unwrap();
    }
    for name in ["claude", "codex", "pi"] {
        write_script(&bin.join(name), "#!/bin/sh\necho '1.2.3'\n");
    }
    write_script(
        &bin.join("git"),
        "#!/bin/sh\nfor arg in \"$@\"; do\n  if [ \"$arg\" = --short ]; then cat \"$2/commit\"; fi\n  if [ \"$arg\" = status ]; then printf '%s\\n' \"$*\" >> \"$HOME/status.log\"; fi\n  if [ \"$arg\" = fetch ]; then\n    printf '%s\\n' \"$*\" >> \"$HOME/fetch.log\"\n    if [ \"$GIT_TERMINAL_PROMPT\" != 0 ]; then echo 'unexpected credential prompt' >&2; exit 2; fi\n    echo 'fatal: could not read Username: terminal prompts disabled' >&2\n    exit 1\n  fi\ndone\nexit 0\n",
    );
    serve(move || async move {
        let config = format!(
            "[harness]\nhome = {:?}\npath = [{:?}, \"/usr/bin\", \"/bin\"]\n",
            home,
            home.join("bin")
        );
        let node = Node::start(&[sessions::LISTING, ahjo_harness::LISTING], &config)
            .await
            .unwrap();
        Started::new(node, Fixture { home })
    })
}
/// The page on its Skills view.
fn on_skills<'a>(
    running: &Served<Fixture>,
    cx: &'a mut TestAppContext,
) -> (Entity<Shell>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let path = running.home.join("app.json");
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_harness_app::build],
            Some(url),
            Some(path),
            window,
            cx,
        )
    });
    until(cx, "node link", |cx| {
        shell.read_with(cx, |shell, cx| {
            shell.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    // The checkouts are on the Skills view.
    let at = cx.debug_bounds("harness-sub-skills").unwrap().center();
    cx.simulate_click(at, Modifiers::none());
    (shell, cx)
}

#[gpui::test]
fn failed_fetch_is_reported_once_without_marking_available_harnesses_broken(
    cx: &mut TestAppContext,
) {
    let running = start(&["kit", "extras"]);
    let (shell, cx) = on_skills(&running, cx);
    until(cx, "local checkout report", |cx| {
        cx.debug_bounds("agents-checkout-~/kit").is_some()
            && cx.debug_bounds("agents-checkout-~/extras").is_some()
    });
    assert!(
        !running.home.join("fetch.log").exists(),
        "opening the page must not fetch"
    );
    let click = |cx: &mut VisualTestContext, selector: &str| {
        let at = cx
            .debug_bounds(Box::leak(selector.to_owned().into_boxed_str()))
            .expect(selector)
            .center();
        cx.simulate_click(at, Modifiers::none());
    };
    let failure = |name: &str| -> &'static str {
        Box::leak(format!("agents-sync-failure-{}-~/{name}", running.id).into_boxed_str())
    };
    let message = "agents-sync-message-Sync failed: fatal: could not read Username: terminal prompts disabled";
    assert!(cx.debug_bounds(failure("kit")).is_none());

    // A checkout offers its Sync; a failed one says so in its detail.
    click(cx, "agents-checkout-~/kit");
    let sync_kit = format!("agents-sync-{}-~/kit", running.id);
    until(cx, "sync kit", |cx| {
        cx.debug_bounds(Box::leak(sync_kit.clone().into_boxed_str()))
            .is_some()
    });
    click(cx, &sync_kit);
    until(cx, "kit's failure", |cx| {
        cx.debug_bounds(failure("kit")).is_some()
    });
    assert!(cx.debug_bounds(message).is_some(), "the failure in words");
    for name in ["claude", "codex", "pi"] {
        let available = Box::leak(format!("agents-tool-state-{name}-available").into_boxed_str());
        let broken = Box::leak(format!("agents-tool-state-{name}-broken").into_boxed_str());
        assert!(
            cx.debug_bounds(available).is_some(),
            "{name} should be available"
        );
        assert!(cx.debug_bounds(broken).is_none());
    }
    click(cx, "agents-checkout-~/extras");
    let sync_extras = format!("agents-sync-{}-~/extras", running.id);
    until(cx, "sync extras", |cx| {
        cx.debug_bounds(Box::leak(sync_extras.clone().into_boxed_str()))
            .is_some()
    });
    click(cx, &sync_extras);
    until(cx, "extras' failure", |cx| {
        cx.debug_bounds(failure("extras")).is_some()
    });

    // The overview has each failed checkout once, with its fix.
    click(cx, "agents-overview");
    until(cx, "both failures in the overview", |cx| {
        cx.debug_bounds(failure("kit")).is_some() && cx.debug_bounds(failure("extras")).is_some()
    });
    assert!(cx.debug_bounds("agents-ready").is_none());
    assert!(
        cx.debug_bounds(Box::leak(sync_kit.clone().into_boxed_str()))
            .is_some()
    );
    cx.run_until_parked();
    assert!(
        shell.read_with(cx, |shell, cx| shell
            .hub()
            .read(cx)
            .frame
            .read(cx)
            .status
            .as_ref()
            .is_none_or(|status| !status.text.contains("could not read Username"))),
        "fetch details must not appear in an unsolicited status error"
    );
    assert_eq!(
        std::fs::read_to_string(running.home.join("fetch.log"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    let old_reads = std::fs::read_to_string(running.home.join("status.log"))
        .unwrap()
        .lines()
        .count();
    click(cx, "agents-refresh");
    until(cx, "local refresh completes", |_| {
        std::fs::read_to_string(running.home.join("status.log"))
            .is_ok_and(|text| text.lines().count() > old_reads)
    });
    until(cx, "failures persist through local refresh", |cx| {
        cx.debug_bounds(failure("kit")).is_some() && cx.debug_bounds(failure("extras")).is_some()
    });
    assert_eq!(
        std::fs::read_to_string(running.home.join("fetch.log"))
            .unwrap()
            .lines()
            .count(),
        2
    );
}

/// Two checkouts of one name are told apart by their paths: each is opened,
/// linked and synced as itself (ahjo-s3kcz).
#[gpui::test]
fn two_checkouts_of_one_name_are_each_their_own(cx: &mut TestAppContext) {
    let running = start(&["kit", "work/kit"]);
    let linked = running.home.join(".claude/skills");
    std::fs::create_dir_all(&linked).unwrap();
    let (_shell, cx) = on_skills(&running, cx);
    let of = |what: &str, path: &str| format!("agents-{what}-{}-~/{path}", running.id);
    until(cx, "a Link for each in the overview", |cx| {
        bounds(cx, &of("link", "kit")).is_some() && bounds(cx, &of("link", "work/kit")).is_some()
    });
    click(cx, &of("link", "work/kit"));
    let is_linked = |skill: &str| linked.join(skill).exists();
    until(cx, "the second one's link", |_| is_linked("work-kit-skill"));
    assert!(!is_linked("kit-skill"));
    until(cx, "nothing more to link in it", |cx| {
        bounds(cx, &of("link", "work/kit")).is_none()
    });

    // In its own detail each has its own Sync, and its own failure.
    click(cx, "agents-checkout-~/work/kit");
    assert!(bounds(cx, "agents-commit-at-work-kit").is_some());
    click(cx, &of("sync", "work/kit"));
    until(cx, "the second one's failure", |cx| {
        bounds(cx, &of("sync-failure", "work/kit")).is_some()
    });
    click(cx, "agents-checkout-~/kit");
    until(cx, "the first one", |cx| {
        bounds(cx, &of("sync", "kit")).is_some()
    });
    assert!(bounds(cx, "agents-commit-at-kit").is_some());
    assert!(bounds(cx, &of("sync-failure", "kit")).is_none());
    assert!(bounds(cx, &of("sync", "work/kit")).is_none());
    click(cx, &of("link", "kit"));
    until(cx, "the first one's link", |_| is_linked("kit-skill"));

    // Both failed, the overview has a Sync for each.
    click(cx, &of("sync", "kit"));
    until(cx, "the first one's failure", |cx| {
        bounds(cx, &of("sync-failure", "kit")).is_some()
    });
    click(cx, "agents-overview");
    let fetches = |path: &str| {
        let log = std::fs::read_to_string(running.home.join("fetch.log")).unwrap();
        let at = running.home.join(path);
        let mine = |line: &&str| line.split(' ').any(|word| Path::new(word) == at);
        log.lines().filter(mine).count()
    };
    for (path, counts) in [("work/kit", (1, 2)), ("kit", (2, 2))] {
        click(cx, &of("sync", path));
        until(cx, &format!("{path} fetched again"), |_| {
            (fetches("kit"), fetches("work/kit")) == counts
        });
    }
    let _ = std::fs::remove_dir_all(&running.home);
}
