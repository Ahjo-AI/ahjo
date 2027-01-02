#![cfg(unix)]
mod common;
use ahjo_node_kit::{Listing, NodeClient};
use ahjo_testkit::app::{Served, Started, click, serve, until};
use ahjo_testkit::{node::Node, sessions};
use gpui::{TestAppContext, VisualTestContext};
const AREAS: &[Listing] = &[sessions::LISTING, ahjo_issue::LISTING, ahjo_relays::LISTING];
fn start() -> Served<()> {
    serve(move || async move {
        let node = Node::start(AREAS, "").await.unwrap();
        Started::new(node, ())
    })
}
fn has(cx: &mut VisualTestContext, selector: &str) -> bool {
    cx.debug_bounds(Box::leak(selector.to_owned().into_boxed_str()))
        .is_some()
}
#[gpui::test]
fn creates_and_renames_a_relay_with_cancel_and_conflict_guard(cx: &mut TestAppContext) {
    let running = start();
    let settings = std::env::temp_dir()
        .join(format!("ahjo-manage-{}", std::process::id()))
        .join("app.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_relays_app::build],
            Some(url),
            Some(settings),
            window,
            cx,
        )
    });
    until(cx, "new relay", |cx| has(cx, "new-relay"));
    click(cx, "new-relay");
    until(cx, "create form", |cx| has(cx, "relay-form-name"));
    cx.simulate_input("Abandoned");
    // A draft is not lost to Escape or a stray press: the form says so.
    cx.simulate_keystrokes("escape");
    until(cx, "draft kept", |cx| has(cx, "relay-form-error"));
    let form = cx.debug_bounds("relay-form").unwrap();
    let outside = gpui::point(form.right() + gpui::px(40.), form.bottom() + gpui::px(40.));
    cx.simulate_click(outside, gpui::Modifiers::none());
    assert!(has(cx, "relay-form"), "a press outside keeps the draft");
    click(cx, "relay-form-cancel");
    until(cx, "form canceled", |cx| !has(cx, "relay-form"));
    click(cx, "new-relay");
    until(cx, "fresh create form", |cx| has(cx, "relay-form-name"));
    cx.simulate_input("@@@");
    click(cx, "relay-form-submit");
    until(cx, "invalid title", |cx| has(cx, "relay-form-error"));
    click(cx, "relay-form-name");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Release");
    click(cx, "relay-form-submit");
    until(cx, "created", |cx| !has(cx, "relay-form"));
    // Rename and Delete wait in the relay head's "…" menu.
    let menu = |cx: &mut VisualTestContext, label: &str| {
        until(cx, "relay menu", |cx| has(cx, "relay-more"));
        click(cx, "relay-more");
        let row = format!("menu-label-{label}");
        until(cx, "menu row", |cx| has(cx, &row));
        click(cx, &row);
    };
    until(cx, "release shown", |cx| has(cx, "pane-title-Release"));
    // The name is edited where it stands, in the head.
    menu(cx, "Rename");
    until(cx, "rename in the head", |cx| has(cx, "relay-form-name"));
    let field = cx.debug_bounds("relay-form-name").unwrap();
    let head = cx.debug_bounds("relay-more").unwrap();
    assert!(
        (field.center().y - head.center().y).abs() < gpui::px(12.),
        "{field:?} on the head's line with {head:?}"
    );
    assert!(!has(cx, "relay-form"), "no form for a rename");
    // Esc lets it go, keeping the name.
    cx.simulate_input(" draft");
    cx.simulate_keystrokes("escape");
    until(cx, "rename let go", |cx| !has(cx, "relay-form-name"));
    until(cx, "name kept", |cx| has(cx, "pane-title-Release"));
    // A click elsewhere renames it, as Enter does. Focus leaving a field
    // is seen only in a window drawn active with the field focused.
    menu(cx, "Rename");
    until(cx, "rename in the head", |cx| has(cx, "relay-form-name"));
    cx.update(|window, _| window.activate_window());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.simulate_input("Clicked");
    click(cx, "relay-filter");
    until(cx, "renamed by a click elsewhere", |cx| {
        !has(cx, "relay-form-name") && has(cx, "pane-title-Clicked")
    });
    menu(cx, "Rename");
    until(cx, "rename in the head again", |cx| {
        has(cx, "relay-form-name")
    });
    cx.simulate_keystrokes("ctrl-a backspace enter");
    until(cx, "name required", |cx| has(cx, "relay-form-error"));
    cx.simulate_input("Renamed");
    cx.simulate_keystrokes("enter");
    until(cx, "renamed", |cx| !has(cx, "relay-form-name"));
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let read = || {
        runtime.block_on(async {
            let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
            common::call(
                &client,
                "relay_show",
                serde_json::json!({"relay":"release","full":true}),
            )
            .await
            .unwrap()
        })
    };
    assert_eq!(read()["relay"]["title"], "Renamed");
    menu(cx, "Rename");
    until(cx, "rename again", |cx| has(cx, "relay-form-name"));
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Draft name");
    runtime.block_on(async {
        let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
        let doc = common::call(&client, "relay_show", serde_json::json!({"relay":"release","full":true})).await.unwrap();
        common::call(&client, "relay_edit", serde_json::json!({"relay":"release", "rev":doc["relay"]["rev"], "changes":[{"title":"External"}]}))
        .await
        .unwrap();
    });
    cx.simulate_keystrokes("enter");
    until(cx, "stale rename refused", |cx| has(cx, "relay-form-error"));
    click(cx, "relay-form-name");
    cx.simulate_keystrokes("ctrl-a ctrl-c");
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("Draft name")
    );
    assert_eq!(read()["relay"]["title"], "External");
    cx.simulate_keystrokes("escape");
    until(cx, "stale rename let go", |cx| !has(cx, "relay-form-name"));
    click(cx, "new-relay");
    until(cx, "second create form", |cx| has(cx, "relay-form-name"));
    cx.simulate_input("Scratch");
    click(cx, "relay-form-submit");
    until(cx, "second relay created", |cx| !has(cx, "relay-form"));
    let listed = format!("relay-{}-scratch", running.id);
    until(cx, "scratch shown", |cx| has(cx, "pane-title-Scratch"));
    menu(cx, "Delete");
    until(cx, "delete asked", |cx| has(cx, "menu-armed"));
    // Beside the "…" it was asked for from, not across the window.
    let asked = cx.debug_bounds("popup").unwrap();
    let more = cx.debug_bounds("relay-more").unwrap();
    assert!(
        (asked.top() - more.bottom()).abs() < gpui::px(12.)
            && (asked.right() - more.right()).abs() < gpui::px(12.),
        "{asked:?} under {more:?}, at its right edge"
    );
    cx.simulate_keystrokes("escape");
    until(cx, "delete let go", |cx| !has(cx, "popup"));
    assert!(has(cx, &listed), "Escape deletes nothing");
    menu(cx, "Delete");
    until(cx, "delete asked again", |cx| has(cx, "menu-armed"));
    click(cx, "menu-label-Delete");
    until(cx, "relay deleted", |cx| {
        !has(cx, "popup") && !has(cx, &listed)
    });
    runtime.block_on(async {
        let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
        assert!(
            common::call(
                &client,
                "relay_show",
                serde_json::json!({"relay":"scratch","full":true})
            )
            .await
            .is_err()
        );
    });
}

/// A right click on a relay in the list has what its head's menu has, for a
/// relay that is not the open one too, and the open one stays open.
#[gpui::test]
fn the_list_renames_copies_and_deletes_a_relay_that_is_not_open(cx: &mut TestAppContext) {
    let running = start();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    let call =
        |name: &str, args: serde_json::Value| runtime.block_on(common::call(&client, name, args));
    for (slug, title) in [("open", "Open"), ("other", "Other")] {
        let args = serde_json::json!({"slug":slug, "title":title, "steps":"Write; Review"});
        call("relay_create", args).unwrap();
    }
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[ahjo_relays_app::build], Some(url), None, window, cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1000.)));
    let row = |slug: &str| format!("relay-{}-{slug}", running.id);
    let (open, other) = (row("open"), row("other"));
    until(cx, "both listed", |cx| has(cx, &open) && has(cx, &other));
    click(cx, &open);
    until(cx, "the relay open", |cx| has(cx, "pane-title-Open"));
    let menu = |cx: &mut VisualTestContext, row: &str| {
        let selector: &'static str = Box::leak(row.to_owned().into_boxed_str());
        let at = cx.debug_bounds(selector).expect("the row").center();
        cx.simulate_mouse_down(at, gpui::MouseButton::Right, gpui::Modifiers::none());
        cx.simulate_mouse_up(at, gpui::MouseButton::Right, gpui::Modifiers::none());
        until(cx, "its menu", |cx| has(cx, "menu-label-Delete"));
    };

    // R picks Rename: the name is edited on its own row.
    menu(cx, &other);
    cx.simulate_keystrokes("r");
    until(cx, "renamed in the list", |cx| has(cx, "relay-form-name"));
    let field = cx.debug_bounds("relay-form-name").unwrap();
    let selector: &'static str = Box::leak(other.clone().into_boxed_str());
    let at = cx.debug_bounds(selector).unwrap();
    assert!(at.contains(&field.center()), "{field:?} in {at:?}");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Second");
    cx.simulate_keystrokes("enter");
    until(cx, "saved", |cx| !has(cx, "relay-form-name"));
    let shown = |slug: &str| call("relay_show", serde_json::json!({"relay":slug, "full":true}));
    assert_eq!(shown("other").unwrap()["relay"]["title"], "Second");
    assert_eq!(shown("open").unwrap()["relay"]["title"], "Open");
    assert!(has(cx, "pane-title-Open"), "the open relay stays open");

    // D copies it, and the copy opens.
    menu(cx, &other);
    cx.simulate_keystrokes("d");
    until(cx, "the copy open", |cx| has(cx, "pane-title-Second copy"));
    let copy = row("second-copy");
    until(cx, "the copy listed", |cx| has(cx, &copy));

    // Delete asks first, and leaves the open relay where it is.
    menu(cx, &other);
    cx.simulate_keystrokes("delete");
    until(cx, "asked", |cx| has(cx, "menu-armed"));
    assert!(shown("other").is_ok(), "nothing is deleted before the yes");
    cx.simulate_keystrokes("delete");
    until(cx, "gone from the list", |cx| !has(cx, &other));
    assert!(shown("other").is_err());
    assert!(has(cx, "pane-title-Second copy"));
}

#[gpui::test]
fn designs_a_multi_gate_relay_and_shows_findings_on_the_canvas(cx: &mut TestAppContext) {
    let running = start();
    let settings = std::env::temp_dir()
        .join(format!("ahjo-design-{}", std::process::id()))
        .join("app.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_relays_app::build],
            Some(url),
            Some(settings),
            window,
            cx,
        )
    });
    cx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1000.)));
    until(cx, "new relay", |cx| has(cx, "new-relay"));
    click(cx, "new-relay");
    until(cx, "new relay form", |cx| has(cx, "relay-form-name"));
    cx.simulate_input("Design journey");
    click(cx, "relay-form-submit");
    let relay = format!("relay-{}-design-journey", running.id);
    until(cx, "relay listing", |cx| has(cx, &relay));
    click(cx, &relay);
    // An empty relay opens on its board, which says to add its Input.
    until(cx, "how to begin", |cx| has(cx, "canvas-empty-input"));
    click(cx, "canvas-empty-input");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    let read = || {
        rt.block_on(common::call(
            &client,
            "relay_show",
            serde_json::json!({"relay":"design-journey","full":true}),
        ))
        .unwrap()["relay"]
            .clone()
    };
    until(cx, "input saved", |_| {
        read()["input_card"].as_array().unwrap().len() == 1
    });
    // The + beside the Input adds the next step, wired from it and open
    // for editing.
    let input = read()["input_card"][0]["id"].as_str().unwrap().to_owned();
    let next = format!("canvas-next-{input}");
    until(cx, "next-step button", |cx| has(cx, &next));
    click(cx, &next);
    until(cx, "next step wired", |_| {
        let m = read();
        m["step"].as_array().unwrap().len() == 1
            && m["wire"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["from"].as_str().unwrap().starts_with(&input))
    });
    until(cx, "next step open", |cx| has(cx, "step-title"));
    // The keyboard is in its Title, whose name is there to type over; with
    // nothing written yet, Ctrl+Z takes the step away as on the board.
    let is_wired = |m: &serde_json::Value| {
        m["step"].as_array().map_or(0, Vec::len) == 1
            && m["wire"].as_array().map_or(0, Vec::len) == 1
    };
    until(cx, "undo ready for the new step", |cx| {
        is_wired(&read()) && has(cx, "undo") && has(cx, "board-ready")
    });
    let undone = |cx: &mut VisualTestContext| {
        until(cx, "the new step undone", |cx| {
            read()["step"].as_array().map_or(0, Vec::len) == 0 && has(cx, "redo")
        });
    };
    let add_again = |cx: &mut VisualTestContext| {
        until(cx, "next-step button again", |cx| has(cx, &next));
        click(cx, &next);
        until(cx, "the step added again", |cx| {
            is_wired(&read()) && has(cx, "step-title") && has(cx, "board-ready")
        });
    };
    cx.simulate_keystrokes("ctrl-z");
    undone(cx);
    add_again(cx);
    cx.simulate_input("Sketch");
    // The field saves a moment after the last key.
    until(cx, "typed over its first name", |cx| {
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        read()["step"][0]["title"] == "Sketch"
    });
    until(cx, "undo ready after naming", |cx| {
        has(cx, "undo") && has(cx, "board-ready")
    });
    click(cx, "undo");
    until(cx, "the name undone", |cx| {
        read()["step"][0]["title"] == "New step" && has(cx, "undo") && has(cx, "board-ready")
    });
    click(cx, "undo");
    undone(cx);
    // One just added, with nothing to redo.
    add_again(cx);
    // The step and its wire were one click, so one Undo takes both, and
    // Undo stays where it was when Redo becomes of use.
    let cards = |cx: &mut VisualTestContext, steps: usize, wires: usize| {
        until(cx, "the step and its wire together", |_| {
            let m = read();
            let count = |of: &str| m[of].as_array().map_or(0, Vec::len);
            (count("step"), count("wire")) == (steps, wires)
        });
    };
    click(cx, "step-save");
    until(cx, "undo ready", |cx| {
        !has(cx, "step-title") && has(cx, "undo") && has(cx, "redo-none")
    });
    let undo_at = cx.debug_bounds("undo").unwrap();
    click(cx, "undo");
    cards(cx, 0, 0);
    until(cx, "redo ready", |cx| has(cx, "redo"));
    let undo_now = (cx.debug_bounds("undo")).or_else(|| cx.debug_bounds("undo-none"));
    assert_eq!(undo_now, Some(undo_at));
    click(cx, "redo");
    cards(cx, 1, 1);
    until(cx, "undo ready again", |cx| has(cx, "undo"));
    // Pressing a card takes the keyboard from the filter. Undo with the
    // step open closes what it takes away.
    let step = read()["step"][0]["id"].as_str().unwrap().to_owned();
    click(cx, "relay-filter");
    click(cx, &format!("relay-card-{step}"));
    until(cx, "the step open again", |cx| has(cx, "step-title"));
    cx.simulate_input("zzz");
    cx.run_until_parked();
    assert!(has(cx, &relay), "typed into the filter");
    click(cx, "undo");
    cards(cx, 0, 0);
    until(cx, "no panel on a step that is gone", |cx| {
        !has(cx, "step-title") && has(cx, "redo")
    });
    click(cx, "redo");
    cards(cx, 1, 1);
    until(cx, "undo ready once more", |cx| has(cx, "undo"));
    // A limit has no card, so the step it caps opens on it.
    click(cx, "relay-more");
    until(cx, "Add limit", |cx| has(cx, "menu-label-Add limit"));
    click(cx, "menu-label-Add limit");
    until(cx, "the new limit shown on its step", |cx| {
        has(cx, "step-title") && has(cx, "limit-attempts")
    });
    assert_eq!(read()["limit"][0]["scope"], step.as_str());
    // Undo takes the limit, so its fields go too; the step stays open.
    until(cx, "the limit can be undone", |cx| has(cx, "undo"));
    click(cx, "undo");
    until(cx, "no fields for a limit that is gone", |cx| {
        !has(cx, "limit-attempts") && has(cx, "step-title") && has(cx, "redo")
    });
    click(cx, "redo");
    until(cx, "the limit back", |_| {
        read()["limit"][0]["scope"] == step.as_str()
    });
    until(cx, "undo ready after the limit", |cx| has(cx, "undo"));
    click(cx, "step-save");
    until(cx, "the step closed", |cx| !has(cx, "step-title"));
    // Once something follows the Input, its + is gone: no wire runs past it.
    until(cx, "+ gone once wired", |cx| !has(cx, &next));
    for (button, field, count) in [("new-step", "step", 2), ("menu-label-Add gate", "gate", 1)] {
        until(cx, "board ready for edit", |cx| has(cx, "board-ready"));
        if button != "new-step" {
            click(cx, "relay-more");
            until(cx, "the rarer cards", |cx| has(cx, button));
        }
        click(cx, button);
        until(cx, "card saved", |_| {
            read()[field].as_array().unwrap().len() == count
        });
    }
    let gate_id = read()["gate"][0]["id"].as_str().unwrap().to_owned();
    until(cx, "board ready to arrange", |cx| has(cx, "board-ready"));
    // Arrange waits in the relay head's "…" menu.
    click(cx, "relay-more");
    until(cx, "the arrange row", |cx| has(cx, "menu-label-Arrange"));
    click(cx, "menu-label-Arrange");
    until(cx, "arranged layout saved", |_| {
        let layout = rt
            .block_on(common::call(
                &client,
                "layout_show",
                serde_json::json!({"relay":"design-journey"}),
            ))
            .unwrap();
        layout["layout"]["card"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["id"] == gate_id && (node["x"] != 200 || node["y"] != 200))
    });
    // What it lacks is counted in the head and listed under the board when
    // asked for.
    until(cx, "the count of what it lacks", |cx| has(cx, "relay-todo"));
    click(cx, "relay-todo");
    until(cx, "arranged canvas", |cx| {
        has(cx, "canvas-fit") && has(cx, "canvas-findings")
    });
    click(cx, "canvas-fit");
    let gate = format!("relay-card-{gate_id}");
    until(cx, "judge gate card", |cx| has(cx, &gate));
    click(cx, &gate);
    cx.run_until_parked();
    // Who decides is chosen on the gate's panel, and saved as chosen. A new
    // gate is a judge's, and the user is not among the choices: nobody can
    // put the user on a gate.
    until(cx, "gate panel", |cx| has(cx, "decider-judge"));
    assert_eq!(read()["gate"][0]["kinds"][0], "judge");
    assert!(!has(cx, "decider-user"));
    click(cx, "decider-code");
    until(cx, "code gate saved", |_| {
        read()["gate"][0]["kinds"][0] == "code"
    });
    click(cx, "step-save");
    until(cx, "gate panel closed", |cx| !has(cx, "decider-judge"));
    for (button, field, count) in [
        ("menu-label-Add gate", "gate", 2),
        ("menu-label-Add end", "end", 1),
    ] {
        until(cx, "board ready for edit", |cx| has(cx, "board-ready"));
        if button != "new-step" {
            click(cx, "relay-more");
            until(cx, "the rarer cards", |cx| has(cx, button));
        }
        click(cx, button);
        until(cx, "card saved", |_| {
            read()[field].as_array().unwrap().len() == count
        });
    }
    let doc = read();
    assert_eq!(doc["gate"][1]["kinds"][0], "judge");
    let selector = format!("validation-card-{}", doc["step"][0]["id"].as_str().unwrap());
    until(cx, "finding on a step card", |cx| has(cx, &selector));
}

/// The device a new relay was to be made on goes offline: the form still
/// says so, keeps what was typed, and makes it on the other when told to.
/// An offline device is not offered to a form that did not choose it.
#[gpui::test]
fn a_new_relay_can_be_moved_off_a_device_that_went_offline(cx: &mut TestAppContext) {
    let (laptop, desk) = (start(), start());
    let choice = |node: &Served<()>| format!("relay-form-node-{}", node.id);
    let (on_laptop, on_desk) = (choice(&laptop), choice(&desk));
    let dir = ahjo_testkit::fresh_dir("ahjo-manage-offline");
    let mut saved = serde_json::json!({"node": laptop.url, "others": [desk.url]});
    for (node, name) in [(&laptop, "laptop"), (&desk, "desk")] {
        saved["nodes"][&node.id] =
            serde_json::json!({"name": name, "device": name, "environment": "linux"});
    }
    let settings = dir.join("app.json");
    std::fs::write(&settings, saved.to_string()).unwrap();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[ahjo_relays_app::build], None, Some(settings), window, cx)
    });
    click(cx, "new-relay");
    until(cx, "both devices", |cx| {
        has(cx, &on_laptop) && has(cx, &on_desk)
    });
    click(cx, &on_laptop);
    click(cx, "relay-form-name");
    cx.simulate_input("Release");

    drop(laptop);
    until(cx, "said to be offline", |cx| {
        has(cx, &format!("{on_laptop}-offline"))
    });
    click(cx, "relay-form-submit");
    until(cx, "why it is not made", |cx| has(cx, "relay-form-error"));
    click(cx, &on_desk);
    until(cx, "the offline one no longer offered", |cx| {
        !has(cx, &on_laptop) && !has(cx, "relay-form-error")
    });
    click(cx, "relay-form-submit");
    until(cx, "made on the other", |cx| {
        !has(cx, "relay-form") && has(cx, "pane-title-Release")
    });
    drop(desk);
    std::fs::remove_dir_all(dir).unwrap();
}
