//! The Issue page as the user drives it: one project's open work as a
//! tree, the keys, a search across every store, choosing the project, an id
//! in the text and Back, a view command's item, and a new snapshot keeping
//! what the user was doing. The page runs in a test window with no
//! shell; every snapshot it gets is one a test hands it.

use super::{Entry, Issue};
use crate::store::issue::prose::BEAD_LINK;
use crate::store::issue::tests::{Bead, b, repo, store};
use ahjo_issue_contract::{ProjectView as Project, RepoView as Repo, Snapshot, StoreView as Store};
use ahjo_terminals_contract::{FocusedSession, Session, SessionList};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use std::sync::Arc;

/// Two stores linked across, a repository, and one that failed.
pub(crate) fn snapshot() -> Snapshot {
    Snapshot {
        refreshed: 0,
        waits_on_user: None,
        projects: vec![
            store(
                "/srv/data/context",
                vec![
                    b("library-zvi").title("Grill brain ownership").epic(),
                    b("library-zvi.1")
                        .title("Move the remaining records")
                        .parent("library-zvi")
                        .blocked_by(&["ctx-xvl"])
                        .body("The text of library-zvi.1; it waits on ctx-xvl."),
                    b("library-zvi.2")
                        .title("Project homes for every project")
                        .parent("library-zvi")
                        .blocked_by(&["library-zvi.1"]),
                ],
            ),
            store(
                "/srv/other-store",
                vec![
                    b("ctx-xvl")
                        .title("Connector and Ask cite the evidence")
                        .status("closed")
                        .closed("2026-10-20"),
                    b("ctx-old").title("An old question"),
                ],
            ),
            repo(),
            Project::Github(Repo {
                name: "o/broken".into(),
                error: Some("gh: not logged in".into()),
                ..Repo::default()
            }),
        ],
    }
}

fn page(cx: &mut TestAppContext) -> (Entity<Issue>, &mut VisualTestContext) {
    cx.update(|cx| {
        ahjo_app_shell::prepare(cx);
    });
    let (work, cx) = cx.add_window_view(|window, cx| {
        let (tx, _) = async_channel::unbounded();
        let hub = cx.new(|cx| {
            ahjo_app_kit::Hub::new(ahjo_app_kit::link::socket::Net::start(), tx, None, cx)
        });
        Issue::new(ahjo_app_kit::Host::new(&hub), window, cx)
    });
    cx.update(|window, cx| {
        work.update(cx, |w, cx| {
            w.project = Some("/srv/data/context".into());
            w.snapshots.insert("node".into(), Arc::new(snapshot()));
            w.rebuild(cx);
            window.focus(&w.focus, cx);
        })
    });
    cx.run_until_parked();
    (work, cx)
}

/// The list as (id, depth), labels as their words.
fn listed(work: &Entity<Issue>, cx: &mut VisualTestContext) -> Vec<(String, usize)> {
    work.read_with(cx, |w, _| {
        w.entries
            .iter()
            .map(|e| match e {
                Entry::Item { row, depth, .. } => (w.board.rows[*row].id.clone(), *depth),
                Entry::Label(l) => (l.to_string(), 0),
                Entry::More(n) => (format!("{n} more"), 0),
            })
            .collect()
    })
}

fn shown(work: &Entity<Issue>, cx: &mut VisualTestContext) -> Option<String> {
    work.read_with(cx, |w, _| w.shown_row().map(|i| w.board.rows[i].id.clone()))
}

fn select(work: &Entity<Issue>, cx: &mut VisualTestContext, id: &str) {
    cx.update(|_, cx| {
        work.update(cx, |w, cx| {
            let row = w.board.rows.iter().position(|r| r.id == id).unwrap();
            w.select(row, cx);
        })
    });
}

fn tree() -> Vec<(String, usize)> {
    vec![
        ("library-zvi".into(), 0),
        ("library-zvi.1".into(), 1),
        ("library-zvi.2".into(), 1),
    ]
}

#[gpui::test]
fn opens_on_the_projects_open_work_as_a_tree_with_the_first_item_shown(cx: &mut TestAppContext) {
    let (work, cx) = page(cx);
    assert_eq!(listed(&work, cx), tree());
    assert_eq!(shown(&work, cx).as_deref(), Some("library-zvi"));
    // Drawn: the item's title heads the detail.
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("issue-card-title-Grill brain ownership")
            .is_some()
    );
    assert!(cx.debug_bounds("issue-row-library-zvi.2").is_some());
    assert!(
        cx.debug_bounds("issue-row-ctx-old").is_none(),
        "another project's work waits for a search"
    );
}

/// A window height whose work list shows two rows.
const SHORT: f32 = 160.;

#[gpui::test]
fn the_keys_walk_the_tree_and_slash_searches_every_store(cx: &mut TestAppContext) {
    let (work, cx) = page(cx);
    cx.simulate_keystrokes("j");
    assert_eq!(shown(&work, cx).as_deref(), Some("library-zvi.1"));
    cx.simulate_keystrokes("down");
    assert_eq!(shown(&work, cx).as_deref(), Some("library-zvi.2"));
    cx.simulate_keystrokes("j");
    assert_eq!(
        shown(&work, cx).as_deref(),
        Some("library-zvi.2"),
        "the walk stops at the end"
    );
    cx.simulate_keystrokes("k up");
    assert_eq!(shown(&work, cx).as_deref(), Some("library-zvi"));
    // End and Home go to the ends; a page down from the top goes no
    // further than the last row.
    cx.simulate_keystrokes("end");
    assert_eq!(shown(&work, cx).as_deref(), Some("library-zvi.2"));
    cx.simulate_keystrokes("home");
    assert_eq!(shown(&work, cx).as_deref(), Some("library-zvi"));
    cx.simulate_keystrokes("pagedown");
    assert_eq!(shown(&work, cx).as_deref(), Some("library-zvi.2"));
    cx.simulate_keystrokes("pageup");
    assert_eq!(shown(&work, cx).as_deref(), Some("library-zvi"));
    // A page is the list drawn less a row: in a window that shows two rows
    // of work, one row, though the project list, drawn taller before, is
    // not the one shown.
    cx.simulate_keystrokes("p");
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(SHORT)));
    cx.run_until_parked();
    assert_eq!(work.read_with(cx, |w, _| w.page_rows()), 1);
    cx.simulate_keystrokes("pagedown");
    assert_eq!(shown(&work, cx).as_deref(), Some("library-zvi.1"));
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(800.)));
    cx.run_until_parked();
    cx.simulate_keystrokes("home");

    // `/` puts the keys in the search; it answers as it is typed, this
    // project's first, finished work too.
    cx.simulate_keystrokes("/");
    cx.simulate_input("evidence");
    assert_eq!(
        listed(&work, cx),
        [("Other projects".to_string(), 0), ("ctx-xvl".into(), 0)]
    );
    // The item in hand stays while the list narrows; Enter takes the
    // first match.
    assert_eq!(shown(&work, cx).as_deref(), Some("library-zvi"));
    cx.simulate_keystrokes("enter");
    assert_eq!(shown(&work, cx).as_deref(), Some("ctx-xvl"));
    // Escape clears it, and the tree is back.
    cx.simulate_keystrokes("escape");
    assert_eq!(listed(&work, cx), tree());
}

#[gpui::test]
fn a_search_that_matches_nothing_shows_no_item(cx: &mut TestAppContext) {
    let (work, cx) = page(cx);
    cx.simulate_keystrokes("j /");
    cx.simulate_input("qqxyzzy");
    assert!(listed(&work, cx).is_empty());
    assert_eq!(shown(&work, cx), None, "no unrelated item stays beside it");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("issue-card-title-Move the remaining records")
            .is_none()
    );
    // The search cleared, the item that was in hand is back.
    cx.simulate_keystrokes("escape");
    assert_eq!(shown(&work, cx).as_deref(), Some("library-zvi.1"));
}

#[gpui::test]
fn with_nothing_chosen_no_project_shows_until_every_one_is_read(cx: &mut TestAppContext) {
    let (work, cx) = page(cx);
    let unread = |project: &mut Project| {
        if let Project::Beads(s) = project {
            s.items = None;
        }
    };
    // The store whose work moved last is still being read: the page waits
    // rather than showing the other one first.
    let mut partial = snapshot();
    unread(&mut partial.projects[0]);
    cx.update(|_, cx| {
        work.update(cx, |w, cx| {
            w.project = None;
            w.settled = None;
            w.snapshots.insert("node".into(), Arc::new(partial));
            w.rebuild(cx);
        })
    });
    work.read_with(cx, |w, cx| assert_eq!(w.project(cx), None));
    cx.update(|_, cx| {
        work.update(cx, |w, cx| {
            w.snapshots.insert("node".into(), Arc::new(snapshot()));
            w.rebuild(cx);
        })
    });
    let first = work.read_with(cx, |w, cx| w.project(cx));
    assert!(first.is_some());
    // And it stays, whatever moves in another project later.
    let mut later = snapshot();
    unread(&mut later.projects[0]);
    cx.update(|_, cx| {
        work.update(cx, |w, cx| {
            w.snapshots.insert("node".into(), Arc::new(later));
            w.rebuild(cx);
        })
    });
    work.read_with(cx, |w, cx| assert_eq!(w.project(cx), first));
}

#[gpui::test]
fn p_chooses_the_project_by_its_name_and_the_choice_stays(cx: &mut TestAppContext) {
    let (work, cx) = page(cx);
    cx.simulate_keystrokes("p");
    assert!(work.read_with(cx, |w, _| w.picking));
    cx.simulate_input("other");
    let names = work.read_with(cx, |w, cx| {
        w.projects_listed(cx)
            .into_iter()
            .map(|p| w.board.projects[p].path.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(names, ["/srv/other-store"]);
    cx.simulate_keystrokes("enter");
    work.read_with(cx, |w, _| {
        assert!(!w.picking);
        assert_eq!(w.project.as_deref(), Some("/srv/other-store"));
        assert_eq!(w.query, "", "the name typed was not a search");
    });
    assert_eq!(listed(&work, cx), [("ctx-old".to_string(), 0)]);
    // Escape leaves a choice unmade.
    cx.simulate_keystrokes("p");
    cx.simulate_input("context");
    cx.simulate_keystrokes("escape");
    work.read_with(cx, |w, _| {
        assert!(!w.picking);
        assert_eq!(w.project.as_deref(), Some("/srv/other-store"));
    });
}

#[gpui::test]
fn with_no_choice_the_focused_sessions_folder_names_the_project(cx: &mut TestAppContext) {
    let (work, cx) = page(cx);
    cx.update(|_, cx| {
        work.update(cx, |w, cx| {
            w.project = None;
            w.sessions = Some(cx.new(|_| SessionList {
                sessions: vec![Session {
                    node: "node".into(),
                    name: "shell".into(),
                    cwd: Some("/srv/other-store/src".into()),
                    ..Session::default()
                }],
                focused: Some(FocusedSession {
                    node: "node".into(),
                    user: String::new(),
                    name: "shell".into(),
                }),
            }));
            w.relist(cx);
        })
    });
    assert_eq!(listed(&work, cx), [("ctx-old".to_string(), 0)]);
}

#[gpui::test]
fn an_id_in_the_text_shows_that_item_and_back_returns(cx: &mut TestAppContext) {
    let (work, cx) = page(cx);
    select(&work, cx, "library-zvi.1");
    let trail =
        |work: &Entity<Issue>, cx: &mut VisualTestContext| work.read_with(cx, |w, _| w.trail.len());
    assert_eq!(
        trail(&work, cx),
        0,
        "nothing behind a row chosen in the list"
    );
    cx.update(|_, cx| {
        work.update(cx, |w, cx| {
            let project = w.board.rows[w.selected_row().unwrap()].project;
            w.follow_link(&format!("{BEAD_LINK}ctx-xvl"), project, cx);
            // A family row is followed the same way.
            w.follow("bead:n:/srv/data/context#library-zvi.2", cx);
        })
    });
    assert_eq!(shown(&work, cx).as_deref(), Some("library-zvi.2"));
    assert_eq!(trail(&work, cx), 2);
    cx.simulate_keystrokes("alt-left");
    assert_eq!(shown(&work, cx).as_deref(), Some("ctx-xvl"));
    cx.update(|_, cx| work.update(cx, |w, cx| w.back(cx)));
    assert_eq!(shown(&work, cx).as_deref(), Some("library-zvi.1"));
    cx.simulate_keystrokes("alt-left");
    assert_eq!(
        shown(&work, cx).as_deref(),
        Some("library-zvi.1"),
        "nothing behind"
    );
    // `#10` in an issue's text shows that issue.
    select(&work, cx, "#11");
    cx.update(|_, cx| {
        work.update(cx, |w, cx| {
            let project = w.board.rows[w.selected_row().unwrap()].project;
            w.follow_link("#10", project, cx)
        })
    });
    assert_eq!(shown(&work, cx).as_deref(), Some("#10"));
}

#[gpui::test]
fn an_item_a_command_asks_for_shows_from_any_project(cx: &mut TestAppContext) {
    let (work, cx) = page(cx);
    cx.update(|_, cx| {
        work.update(cx, |w, cx| {
            w.wanted = Some(("bead:n:/srv/other-store#ctx-old".into(), None));
            w.open_wanted(cx);
        })
    });
    assert_eq!(shown(&work, cx).as_deref(), Some("ctx-old"));
    assert_eq!(listed(&work, cx), tree(), "the project stays");
}

#[gpui::test]
fn a_new_snapshot_keeps_the_search_and_the_item_shown(cx: &mut TestAppContext) {
    let (work, cx) = page(cx);
    cx.simulate_keystrokes("/");
    cx.simulate_input("zvi");
    select(&work, cx, "library-zvi.1");
    let mut next = snapshot();
    if let Project::Beads(s) = &mut next.projects[0] {
        let items = s.items.as_mut().unwrap();
        items.push(b("library-zvi.3").parent("library-zvi"));
    }
    cx.update(|_, cx| {
        work.update(cx, |w, cx| {
            w.snapshots.insert("node".into(), Arc::new(next));
            w.rebuild(cx);
        })
    });
    assert_eq!(shown(&work, cx).as_deref(), Some("library-zvi.1"));
    work.read_with(cx, |w, _| assert_eq!(w.query, "zvi"));
    assert_eq!(listed(&work, cx).len(), 4);
}

#[gpui::test]
fn a_snapshot_frame_is_read_off_the_window_and_lists_when_it_lands(cx: &mut TestAppContext) {
    let (work, cx) = page(cx);
    let mut next = snapshot();
    if let Project::Beads(s) = &mut next.projects[0] {
        s.items
            .as_mut()
            .unwrap()
            .push(b("library-new").title("Arrived"));
    }
    let body = serde_json::to_vec(&next).unwrap();
    cx.update(|window, cx| {
        work.update(cx, |w, cx| {
            ahjo_app_kit::Page::frame(
                w,
                &ahjo_core::NodeId("node".into()),
                ahjo_issue_contract::SNAPSHOT,
                &body,
                window,
                cx,
            )
        })
    });
    cx.run_until_parked();
    assert!(listed(&work, cx).contains(&("library-new".to_string(), 0)));
}

#[gpui::test]
fn an_unreadable_snapshot_sets_the_error_until_the_next_valid_snapshot(cx: &mut TestAppContext) {
    let (work, cx) = page(cx);
    let mut send = |body: &[u8]| {
        cx.update(|window, cx| {
            work.update(cx, |w, cx| {
                ahjo_app_kit::Page::frame(
                    w,
                    &ahjo_core::NodeId("node".into()),
                    ahjo_issue_contract::SNAPSHOT,
                    body,
                    window,
                    cx,
                )
            })
        });
        cx.run_until_parked();
        work.read_with(cx, |w, _| w.frame_errors.get("node").cloned())
    };
    let error = send(b"{").expect("a visible snapshot error");
    assert!(error.starts_with("The node sent issue data this app cannot read:"));
    assert_eq!(send(&serde_json::to_vec(&snapshot()).unwrap()), None);
}

#[gpui::test]
fn the_item_menu_copies_its_id(cx: &mut TestAppContext) {
    let (work, cx) = page(cx);
    cx.update(|window, cx| {
        work.update(cx, |w, cx| {
            let row = w.board.rows.iter().position(|r| r.id == "#10").unwrap();
            let key = crate::RowKey::of(&w.board.rows[row]);
            let menu = w.item_menu(&key, cx);
            assert_eq!(
                menu.iter()
                    .take(2)
                    .map(|r| r.label.as_str())
                    .collect::<Vec<_>>(),
                ["Copy id", "Copy id and title"]
            );
            (menu[0].run.as_ref().unwrap())(window, cx);
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some("o/r#10")
            );
        });
    });
}

#[gpui::test]
fn reveal_shows_the_named_nodes_copy(cx: &mut TestAppContext) {
    let (work, cx) = page(cx);
    cx.update(|window, cx| {
        work.update(cx, |w, cx| {
            let mut second = snapshot();
            if let Project::Beads(store) = &mut second.projects[0] {
                store.items.as_mut().unwrap()[0].title = "Other node".into();
            }
            w.snapshots.insert("other".into(), Arc::new(second));
            w.rebuild(cx);
            <Issue as ahjo_app_kit::Page>::answer(
                w,
                ahjo_app_kit::Ask::Reveal {
                    what: "item".into(),
                    id: "bead:n:/srv/data/context#library-zvi".into(),
                    node: Some(ahjo_core::NodeId("other".into())),
                    part: None,
                    beside: false,
                },
                "test",
                window,
                cx,
            );
            let row = w.selected_row().unwrap();
            assert_eq!(w.board.rows[row].title, "Other node");
            assert_eq!(w.selected_node.as_deref(), Some("other"));
        })
    });
}

#[gpui::test]
fn says_it_is_reading_while_no_project_has_answered(cx: &mut TestAppContext) {
    let (work, cx) = page(cx);
    cx.update(|_, cx| {
        work.update(cx, |w, cx| {
            let reading = Snapshot {
                refreshed: 0,
                waits_on_user: None,
                projects: vec![Project::Beads(Store {
                    folder: "/srv/data/context".into(),
                    ..Default::default()
                })],
            };
            w.snapshots.insert("node".into(), Arc::new(reading));
            w.rebuild(cx);
        })
    });
    cx.run_until_parked();
    let label = work.read_with(cx, |w, _| w.board.projects[0].label.clone());
    let words: &'static str = format!("empty-Reading {label}…").leak();
    assert!(cx.debug_bounds(words).is_some());
}

/// The page on `layout`, its clock at UTC and today 2026-10-21, so the
/// fixture's days fall where the test says.
fn on(layout: crate::Layout, cx: &mut TestAppContext) -> (Entity<Issue>, &mut VisualTestContext) {
    let (work, cx) = page(cx);
    cx.update(|_, cx| {
        work.update(cx, |w, cx| {
            w.clock = crate::Clock::utc();
            w.rebuild(cx);
            w.today = day("2026-10-21");
            w.set_layout(layout, false, cx);
        })
    });
    cx.run_until_parked();
    (work, cx)
}

fn day(date: &str) -> crate::Day {
    let ms = crate::store::issue::when::parse(&format!("{date}T12:00:00Z")).unwrap();
    crate::Clock::utc().day(ms)
}

/// The mouse pressed on one day of the strip and let go on another.
fn drag_days(work: &Entity<Issue>, from: &str, to: &str, cx: &mut VisualTestContext) {
    let plot = crate::chart::plot_of(cx.debug_bounds("issue-strip").unwrap());
    let strip = work.read_with(cx, |w, _| crate::chart::strip_of(&w.timeline));
    let at = |date: &str| {
        gpui::point(
            strip.x_of(plot, day(date)) + strip.day_width(plot) / 2.,
            plot.center().y,
        )
    };
    let none = gpui::Modifiers::none();
    cx.simulate_mouse_down(at(from), gpui::MouseButton::Left, none);
    if from != to {
        cx.simulate_mouse_move(at(to), gpui::MouseButton::Left, none);
    }
    cx.simulate_mouse_up(at(to), gpui::MouseButton::Left, none);
    cx.run_until_parked();
}

fn ids(work: &Entity<Issue>, cx: &mut VisualTestContext) -> Vec<String> {
    listed(work, cx).into_iter().map(|(id, _)| id).collect()
}

#[gpui::test]
fn the_time_page_draws_before_any_work_is_read(cx: &mut TestAppContext) {
    cx.update(ahjo_app_shell::prepare);
    let (work, cx) = cx.add_window_view(|window, cx| {
        let (tx, _) = async_channel::unbounded();
        let hub = cx.new(|cx| {
            ahjo_app_kit::Hub::new(ahjo_app_kit::link::socket::Net::start(), tx, None, cx)
        });
        let mut w = Issue::new(ahjo_app_kit::Host::new(&hub), window, cx);
        w.set_layout(crate::Layout::Time, false, cx);
        w
    });
    cx.run_until_parked();
    // It opens on the last week, and draws with nothing read.
    let range = work.read_with(cx, |w, _| w.range).unwrap();
    assert_eq!(range.days(), crate::tokens::OPENING_RANGE);
    assert!(cx.debug_bounds("issue-chart").is_some());
    cx.update(|_, cx| {
        work.update(cx, |w, cx| {
            w.snapshots.insert("node".into(), Arc::new(snapshot()));
            w.rebuild(cx);
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("issue-moved-opened").is_some());
}

#[gpui::test]
fn the_week_the_time_page_opens_on_filters_no_other_layout(cx: &mut TestAppContext) {
    let (work, cx) = on(crate::Layout::Strip, cx);
    let turn = |to, cx: &mut VisualTestContext| {
        cx.update(|_, cx| work.update(cx, |w, cx| w.set_layout(to, false, cx)));
        work.read_with(cx, |w, _| w.range)
    };
    assert!(turn(crate::Layout::Time, cx).is_some());
    assert_eq!(turn(crate::Layout::Strip, cx), None);
    assert_eq!(listed(&work, cx), tree());
    // Days the user chose go along.
    drag_days(&work, "2026-10-19", "2026-10-20", cx);
    let chosen = work.read_with(cx, |w, _| w.range);
    assert!(chosen.is_some());
    assert_eq!(turn(crate::Layout::Time, cx), chosen);
    assert_eq!(turn(crate::Layout::Strip, cx), chosen);
}

#[gpui::test]
fn a_drag_on_the_strip_lists_what_moved_and_a_click_on_the_day_lets_it_go(cx: &mut TestAppContext) {
    let (work, cx) = on(crate::Layout::Strip, cx);
    // No range: the chosen project's tree.
    assert_eq!(listed(&work, cx), tree());
    cx.update(|_, cx| work.update(cx, |w, cx| w.show_every(true, cx)));
    // Pressed on Oct 19 and dragged to Oct 20: only what moved then, from
    // every project; the facets count it.
    drag_days(&work, "2026-10-19", "2026-10-20", cx);
    let mut moved = ids(&work, cx);
    moved.sort();
    // The issue was touched and its pull request opened in those days too.
    assert_eq!(moved, ["#10", "#11", "ctx-xvl"]);
    let counted: usize = work.read_with(cx, |w, _| w.project_counts.iter().sum());
    assert_eq!(counted, 3);
    assert!(cx.debug_bounds("issue-range").is_some());
    // A state chosen narrows the list and what each project counts.
    cx.update(|_, cx| {
        work.update(cx, |w, cx| {
            w.show_state(Some(ahjo_issue_contract::Stand::Done), cx)
        })
    });
    assert_eq!(ids(&work, cx), ["ctx-xvl"]);
    let counted: usize = work.read_with(cx, |w, _| w.project_counts.iter().sum());
    assert_eq!(counted, 1);
    cx.update(|_, cx| work.update(cx, |w, cx| w.show_state(None, cx)));
    // A press on one day takes it; a press on it again lets it go, and the
    // trees of every project come back under their names.
    drag_days(&work, "2026-10-20", "2026-10-20", cx);
    let mut moved = ids(&work, cx);
    moved.sort();
    assert_eq!(moved, ["#10", "ctx-xvl"]);
    drag_days(&work, "2026-10-20", "2026-10-20", cx);
    let listed = ids(&work, cx);
    assert!(listed.contains(&"library-zvi.1".to_string()), "{listed:?}");
    assert!(listed.contains(&"ctx-old".to_string()), "{listed:?}");
}

#[gpui::test]
fn the_arrow_keys_move_the_ends_of_the_days_chosen(cx: &mut TestAppContext) {
    let (work, cx) = on(crate::Layout::Strip, cx);
    let range = |cx: &mut VisualTestContext| work.read_with(cx, |w, _| w.range);
    cx.simulate_keystrokes("left");
    assert_eq!(range(cx), None, "with no days chosen a key chooses none");
    drag_days(&work, "2026-10-18", "2026-10-19", cx);
    cx.simulate_keystrokes("right shift-left");
    assert_eq!(
        range(cx),
        Some(crate::Range::between(day("2026-10-17"), day("2026-10-20")))
    );
}

#[gpui::test]
fn the_last_edge_is_taken_from_beside_the_strip(cx: &mut TestAppContext) {
    let (work, cx) = on(crate::Layout::Strip, cx);
    let range = |cx: &mut VisualTestContext| work.read_with(cx, |w, _| w.range);
    let plot = crate::chart::plot_of(cx.debug_bounds("issue-strip").unwrap());
    let strip = work.read_with(cx, |w, _| crate::chart::strip_of(&w.timeline));
    let (last, wide) = (strip.last(), strip.day_width(plot));
    let beside = gpui::point(plot.right() + gpui::px(3.), plot.center().y);
    let inward = gpui::point(beside.x - wide, beside.y);
    let press = |cx: &mut VisualTestContext| {
        let none = gpui::Modifiers::none();
        cx.simulate_mouse_move(beside, None, none);
        cx.simulate_mouse_down(beside, gpui::MouseButton::Left, none);
        cx.simulate_mouse_move(inward, gpui::MouseButton::Left, none);
        cx.simulate_mouse_up(inward, gpui::MouseButton::Left, none);
        cx.run_until_parked();
    };
    press(cx);
    assert_eq!(range(cx), None, "beside the strip there is no day to take");
    cx.update(|_, cx| {
        work.update(cx, |w, cx| {
            w.choose_range(Some(crate::Range::between(last - 3, last)), cx)
        })
    });
    cx.run_until_parked();
    press(cx);
    assert_eq!(range(cx), Some(crate::Range::between(last - 3, last - 1)));
}

#[gpui::test]
fn the_time_page_says_what_a_range_opened_finished_and_left_idle(cx: &mut TestAppContext) {
    // It opens on the last week. In the chosen project nothing was opened or
    // finished then, so it lists what sat idle instead of nothing.
    let (work, cx) = on(crate::Layout::Time, cx);
    let range = work.read_with(cx, |w, _| w.range).unwrap();
    assert_eq!(
        range,
        crate::Range::between(day("2026-10-15"), day("2026-10-21"))
    );
    let mut idle = ids(&work, cx);
    idle.sort();
    assert_eq!(idle, ["library-zvi", "library-zvi.1", "library-zvi.2"]);
    // Untouched since Oct 1: idle for 14 days by Oct 21, not for 30.
    assert_eq!(work.read_with(cx, |w, _| w.idle_days), 14);
    cx.update(|_, cx| work.update(cx, |w, cx| w.set_idle_days(30, cx)));
    assert!(ids(&work, cx).is_empty());
    cx.update(|_, cx| work.update(cx, |w, cx| w.set_idle_days(14, cx)));
    // Every project: the pull request opened in those days.
    cx.update(|_, cx| {
        work.update(cx, |w, cx| {
            w.show_every(true, cx);
            w.show_moved(crate::Moved::Opened, cx);
        })
    });
    assert_eq!(ids(&work, cx), ["#11"]);
    cx.update(|_, cx| work.update(cx, |w, cx| w.show_moved(crate::Moved::Closed, cx)));
    assert_eq!(ids(&work, cx), ["ctx-xvl"]);
    cx.update(|_, cx| work.update(cx, |w, cx| w.show_moved(crate::Moved::Idle, cx)));
    let idle = ids(&work, cx);
    assert!(idle.contains(&"ctx-old".to_string()), "{idle:?}");
    assert!(!idle.contains(&"ctx-xvl".to_string()), "{idle:?}");
}

#[gpui::test]
fn a_full_screen_window_gives_the_list_more_room_and_the_item_a_second_column(
    cx: &mut TestAppContext,
) {
    let (work, cx) = page(cx);
    select(&work, cx, "library-zvi.1");
    let bounds = |cx: &mut VisualTestContext, name: &'static str| {
        cx.run_until_parked();
        cx.debug_bounds(name)
            .unwrap_or_else(|| panic!("{name} is drawn"))
    };
    // Full screen at 1920 by 1080: the list is wider than its usual width,
    // and what the item stands among is a column beside its text.
    cx.simulate_resize(gpui::size(gpui::px(1920.), gpui::px(1080.)));
    cx.run_until_parked();
    let list = bounds(cx, "issue-grip");
    assert!(
        f32::from(list.origin.x) > crate::tokens::LIST_W + crate::tokens::FACETS_W,
        "the list grew: its edge at {:?}",
        list.origin.x
    );
    let (aside, text) = (bounds(cx, "issue-aside"), bounds(cx, "issue-text"));
    assert!(
        aside.left() >= text.right(),
        "beside: {aside:?} after {text:?}"
    );
    assert!(aside.top() <= text.top(), "level with the text");
    // At 900 wide the same item stacks: its relations above its text.
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(800.)));
    let (aside, text) = (bounds(cx, "issue-aside"), bounds(cx, "issue-text"));
    assert!(
        aside.bottom() <= text.top(),
        "above: {aside:?} over {text:?}"
    );
    // However wide the list was dragged, the item keeps its share of what
    // the facets leave, and a drag starts from the edge as drawn.
    cx.update(|_, cx| work.update(cx, |w, cx| w.size_list(Some(800.), false, cx)));
    let grip = bounds(cx, "issue-grip");
    let edge = f32::from(grip.origin.x) - crate::tokens::FACETS_W;
    let most = (900. - crate::tokens::FACETS_W) * crate::tokens::LIST_SHARE;
    assert!(edge <= most, "the list ends at {edge}, past {most}");
    let (from, none) = (grip.center(), gpui::Modifiers::default());
    // A press alone leaves the width he chose for a larger window.
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, none);
    cx.simulate_mouse_up(from, gpui::MouseButton::Left, none);
    assert_eq!(work.read_with(cx, |w, _| w.list_w), Some(800.));
    // So does a drag past the room it has.
    drag(cx, from, 40.);
    assert_eq!(work.read_with(cx, |w, _| w.list_w), Some(800.));
    let to = from - gpui::point(gpui::px(60.), gpui::px(0.));
    cx.simulate_mouse_move(from, None, none);
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, none);
    cx.simulate_mouse_move(to, gpui::MouseButton::Left, none);
    cx.simulate_mouse_up(to, gpui::MouseButton::Left, none);
    let moved = grip.origin.x - bounds(cx, "issue-grip").origin.x;
    assert!(
        (moved - gpui::px(60.)).abs() < gpui::px(2.),
        "moved {moved:?}"
    );
}

/// Drags the list's edge at `from` by `by`.
fn drag(cx: &mut VisualTestContext, from: gpui::Point<gpui::Pixels>, by: f32) {
    let (left, none) = (gpui::MouseButton::Left, gpui::Modifiers::default());
    let to = from + gpui::point(gpui::px(by), gpui::px(0.));
    cx.simulate_mouse_move(from, None, none);
    cx.simulate_mouse_down(from, left, none);
    cx.simulate_mouse_move(to, left, none);
    cx.simulate_mouse_up(to, left, none);
    cx.run_until_parked();
}

/// The list is dragged wider from a width that is no whole number of pixels,
/// its first or one he chose, and by as much as the pointer went
/// (ahjo-s8on4.1).
#[gpui::test]
fn the_list_is_dragged_wider_at_any_width_of_the_window(cx: &mut TestAppContext) {
    let (work, cx) = page(cx);
    for wide in [1900., 1897., 1860., 1851., 1703.] {
        cx.simulate_resize(gpui::size(gpui::px(wide), gpui::px(1000.)));
        for chosen in [None, Some(543.3), Some(543.7)] {
            cx.update(|_, cx| work.update(cx, |w, cx| w.size_list(chosen, false, cx)));
            cx.run_until_parked();
            let first = crate::view::open_width(wide - crate::tokens::FACETS_W);
            let from = cx.debug_bounds("issue-grip").expect("drawn").center();
            drag(cx, from, 60.);
            let now = work.read_with(cx, |w, _| w.list_w).expect("chosen");
            let by = now - chosen.unwrap_or(first);
            assert!((by - 60.).abs() < 1.5, "{chosen:?} in {wide}: by {by}");
        }
    }
}

/// An item's menu and Start name it by key, looked up when used: after
/// the board changed (the row before it gone), its menu is still its own,
/// and once it has left the board there is no menu and Start does
/// nothing (the toast it shows needs a shell, which this window lacks).
/// (A press between a board change and the next draw, which is what made
/// the key matter, is not reproduced: a test window draws before a press.)
#[gpui::test]
fn an_items_acts_follow_it_when_the_board_changes(cx: &mut TestAppContext) {
    let (work, cx) = page(cx);
    cx.update(|window, cx| {
        work.update(cx, |w, cx| {
            let row = w
                .board
                .rows
                .iter()
                .position(|r| r.id == "library-zvi.2")
                .unwrap();
            let key = crate::RowKey::of(&w.board.rows[row]);
            let mut fewer = snapshot();
            if let Project::Beads(s) = &mut fewer.projects[0] {
                s.items
                    .as_mut()
                    .unwrap()
                    .retain(|i| i.id != "library-zvi.1");
            }
            w.snapshots.insert("node".into(), Arc::new(fewer));
            w.rebuild(cx);
            assert_ne!(w.board.position(&key), Some(row), "it moved");
            let menu = w.item_menu(&key, cx);
            let copy = menu.iter().find(|r| r.label == "Copy id").unwrap();
            (copy.run.as_ref().unwrap())(window, cx);
            assert!(
                cx.read_from_clipboard()
                    .and_then(|c| c.text())
                    .is_some_and(|t| t.ends_with("library-zvi.2"))
            );

            let mut gone = snapshot();
            gone.projects.clear();
            w.snapshots.insert("node".into(), Arc::new(gone));
            w.rebuild(cx);
            assert!(w.item_menu(&key, cx).is_empty());
            w.start_session_on(&key, cx);
        })
    });
}

/// The list says how each piece of work stands over what is live on its
/// node, what needs a look first, and the item names who and what is on it.
#[gpui::test]
fn the_list_and_the_item_say_how_work_stands(cx: &mut TestAppContext) {
    let (work, cx) = page(cx);
    let by = |id: &str, status: &str, who: &str| {
        b(id).status(status).with(|i| {
            if !who.is_empty() {
                i.assignees = vec![format!("{who} · claude-code · medium")];
            }
        })
    };
    let items = vec![
        by("w-1", "open", ""),
        by("w-2", "in_progress", "gone"),
        by("w-3", "blocked", "").with(|i| i.labels = vec!["ask-KQ9".into()]),
        by("w-4", "in_progress", "lead"),
        by("w-5", "open", "").blocked_by(&["w-1"]),
    ];
    let live = crate::live::NodeLive {
        live: ahjo_issue_contract::Live {
            sessions: Some(vec![ahjo_issue_contract::Worker {
                name: "lead".into(),
                working: true,
                ..Default::default()
            }]),
            runs: Some(Vec::new()),
        },
        read_at: ahjo_app_kit::hub::now_ms(),
        ..Default::default()
    };
    cx.update(|_, cx| {
        work.update(cx, |w, cx| {
            w.project = Some("/srv/w".into());
            w.live.insert("node".into(), live);
            w.snapshots.insert(
                "node".into(),
                Arc::new(Snapshot {
                    refreshed: 0,
                    waits_on_user: None,
                    projects: vec![store("/srv/w", items)],
                }),
            );
            w.rebuild(cx);
        })
    });
    let said = |work: &Entity<Issue>, cx: &mut VisualTestContext| -> Vec<(String, &'static str)> {
        work.read_with(cx, |w, _| {
            let word = |e: &Entry| match e {
                Entry::Item { row, .. } => (w.board.rows[*row].id.clone(), w.state_word(*row)),
                _ => unreachable!("only items"),
            };
            w.entries.iter().map(word).collect()
        })
    };
    let expected = |rows: [(&str, &'static str); 5]| rows.map(|(id, s)| (id.to_string(), s));
    assert_eq!(
        said(&work, cx),
        expected([
            ("w-2", "nobody on it"),
            ("w-3", "waits on you"),
            ("w-4", "moving"),
            ("w-1", "not started"),
            ("w-5", "waits"),
        ])
    );

    for (id, named, startable) in [
        ("w-2", "issue-on-it-session-gone", true),
        ("w-3", "issue-on-it-ask-KQ9", false),
        ("w-4", "issue-on-it-session-lead", false),
        ("w-5", "issue-on-it-w-1", false),
    ] {
        select(&work, cx, id);
        cx.run_until_parked();
        assert!(cx.debug_bounds(named).is_some(), "{id} names {named}");
        assert_eq!(cx.debug_bounds("issue-start").is_some(), startable, "{id}");
    }
    ahjo_testkit::app::click(cx, "issue-on-it-w-1");
    cx.run_until_parked();
    assert_eq!(shown(&work, cx).as_deref(), Some("w-1"));

    // Sessions that cannot be read say so, and offer no second lead.
    cx.update(|_, cx| {
        work.update(cx, |w, cx| {
            w.live.clear();
            w.rebuild(cx);
        })
    });
    assert_eq!(
        said(&work, cx),
        expected([
            ("w-3", "waits on you"),
            ("w-2", "not known"),
            ("w-4", "not known"),
            ("w-1", "not started"),
            ("w-5", "waits"),
        ])
    );
    select(&work, cx, "w-2");
    cx.run_until_parked();
    assert!(cx.debug_bounds("issue-start").is_none());
}

/// In the shell an agent left behind, a comment would run as a command
/// (ahjo-s8on4.5).
#[gpui::test]
fn a_comment_is_offered_only_to_a_session_that_runs_an_agent(cx: &mut TestAppContext) {
    let (work, cx) = page(cx);
    let worker = |name: &str, last: i64| ahjo_issue_contract::Worker {
        name: name.into(),
        issue: Some("w-1".into()),
        last_output: jiff::Timestamp::from_second(last).ok(),
        ..Default::default()
    };
    let item = b("w-1")
        .status("in_progress")
        .with(|i| i.assignees = vec!["lead · claude-code · medium".into()]);
    work.update(cx, |w, cx| {
        w.project = Some("/srv/w".into());
        let snapshot = Snapshot {
            refreshed: 0,
            waits_on_user: None,
            projects: vec![store("/srv/w", vec![item])],
        };
        w.snapshots.insert("node".into(), Arc::new(snapshot));
        w.rebuild(cx);
        for (agents, told) in [
            (&["lead", "helper"][..], Some("lead")),
            (&["helper"], Some("helper")),
            (&[], None),
        ] {
            let sessions = vec![worker("lead", 1), worker("helper", 2), worker("shell", 3)];
            let live = crate::live::NodeLive {
                live: ahjo_issue_contract::Live {
                    sessions: Some(sessions),
                    runs: None,
                },
                agents: agents.iter().map(|name| name.to_string()).collect(),
                ..Default::default()
            };
            w.live.insert("node".into(), live);
            assert_eq!(w.session_on(0).as_deref(), told, "{agents:?}");
        }
    });
}

/// A comment that may have been saved has to show before it is sent again,
/// also while a busy store has not sent on that there is one more.
#[gpui::test]
fn comments_are_read_again_after_one_that_may_have_arrived(cx: &mut TestAppContext) {
    use crate::drafts::Said;
    use crate::text::Comments;
    use ahjo_issue_contract::commands::IssueComment;
    let (work, cx) = page(cx);
    work.update(cx, |w, cx| {
        let find = |w: &Issue, id: &str| w.board.rows.iter().position(|r| r.id == id).unwrap();
        let (some, none) = (find(w, "library-zvi"), find(w, "library-zvi.2"));
        std::rc::Rc::make_mut(&mut w.board).rows[some].comments = 1;
        let held = vec![IssueComment {
            author: "alpha".into(),
            text: "The first".into(),
            created: "2026-11-02T00:00:00Z".into(),
        }];
        let reference = w.board.rows[some].reference.clone();
        w.comments
            .insert(reference, (1, Comments::Read(held.clone())));
        for row in [some, none] {
            w.want_comments(row, cx);
            assert!(!matches!(w.comments_of(row), Some(Comments::Reading(..))));
            let said = Said::Changed {
                reference: w.board.rows[row].reference.clone(),
                comments: true,
            };
            w.said(&said, cx);
            w.want_comments(row, cx);
        }
        // Those read before stay in sight meanwhile.
        assert_eq!(w.comments_of(some), Some(&Comments::Reading(held, 1)));
        assert_eq!(w.comments_of(none), Some(&Comments::Reading(Vec::new(), 2)));
    });
}

#[test]
fn the_label_for_work_that_waits_on_the_user_shows_only_without_an_ask() {
    let labels = |all: &[&str]| all.iter().map(|l| l.to_string()).collect::<Vec<_>>();
    let shown =
        |all: &[&str]| crate::view::labels_beside_asks(&labels(all), "needs-anna").join(" ");
    assert_eq!(shown(&["ui", "needs-anna", "ask-KQ9"]), "ui");
    assert_eq!(shown(&["ui", "needs-anna"]), "ui needs-anna");
    assert_eq!(shown(&["needs-user", "ask-KQ9"]), "needs-user");
}
