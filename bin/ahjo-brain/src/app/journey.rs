//! Journeys through the window against a brain of the test's own: what
//! opens over the sky closes one at a time, and nothing at the top covers
//! the search, however narrow the window.

use super::*;
use crate::brain::Over;
use crate::brain::made::{INBOX, Made, Server};
use ahjo_testkit::app::{bounds, click, held_still, until};
use gpui::{TestAppContext, VisualTestContext, size};

/// A brain of a few pages in two subjects, linked, and its server.
fn sea_and_wood() -> (Made, Server) {
    let texts = [
        ("sea", ["Tides", "Kelp", "Knots"]),
        ("wood", ["Birch", "Resin", "Axes"]),
    ]
    .into_iter()
    .flat_map(|(subject, titles)| titles.map(|title| (subject, title)))
    .map(|(subject, title)| {
        let path = format!("{subject}/{}.md", title.to_lowercase());
        let text = format!(
            "---\nsummary: What we know of {title}\n---\n# {title}\n\n\
             See [[tides]], [[birch]] and [[kelp]].\n"
        );
        (path, text)
    });
    let texts: Vec<(String, String)> = texts.collect();
    let pages: Vec<(&str, &str)> = texts.iter().map(|(p, t)| (&**p, &**t)).collect();
    let made = Made::of(&pages);
    let server = made.serve();
    (made, server)
}

/// Brain in a test window `w` wide, on the brain of `made` served at `at`,
/// reading `read` once it has come.
pub(super) fn open<'a>(
    (made, at): (&Made, &str),
    w: f32,
    read: Option<&str>,
    cx: &'a mut TestAppContext,
) -> (Entity<BrainApp>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        cx.set_global(Theme::default());
        field::bind_keys(cx);
    });
    let start = Start {
        profile: ahjo_app_kit::profile::Profile::Main,
        brain: made.at(&[at]),
        cache: Some(made.cache()),
        node: at.to_owned(),
        settings: SettingsFile::load(Some(made.dir.join("settings.json"))),
        query: None,
        open: read.map(str::to_string),
        bench: None,
    };
    let (app, cx) = cx.add_window_view(move |window, cx| BrainApp::new(start, window, cx));
    cx.simulate_resize(size(px(w), px(768.)));
    until(cx, "the sky", |cx| {
        // The wait before the rest is asked for is on the test's clock.
        if app.read_with(cx, |a, _| a.news.partial.is_some()) {
            cx.executor().advance_clock(STILL_READING);
        }
        app.read_with(cx, |a, _| {
            let is_all = a.data.is_some() && a.news.partial.is_none();
            is_all && (read.is_none() || a.reading.is_some())
        })
    });
    (app, cx)
}

pub(super) fn shown(cx: &mut VisualTestContext, selector: &str) -> gpui::Bounds<Pixels> {
    let mut at = None;
    until(cx, &format!("{selector} on screen"), |cx| {
        at = bounds(cx, selector);
        at.is_some()
    });
    at.unwrap()
}

pub(super) fn gone(cx: &mut VisualTestContext, selector: &str) {
    until(cx, &format!("{selector} gone"), |cx| {
        bounds(cx, selector).is_none()
    });
}

/// Escape closes what opened last, and only that: the theme picker over
/// the page read, then the menu of the folded actions, then the page.
#[gpui::test]
fn escape_closes_only_the_top(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1024., Some("sea/tides.md"), cx);
    let reading = |cx: &mut VisualTestContext| app.read_with(cx, |a, _| a.reading.is_some());

    cx.simulate_keystrokes("ctrl-t");
    shown(cx, "theme-picker");
    cx.simulate_keystrokes("escape");
    gone(cx, "theme-picker");
    assert!(reading(cx), "the page stays while the picker closes");

    // Narrow beside the page, the actions fold into one chip and its menu.
    click(cx, "more");
    shown(cx, "menu-row-0");
    cx.simulate_keystrokes("escape");
    gone(cx, "menu-row-0");
    assert!(reading(cx), "the page stays while the menu closes");

    cx.simulate_keystrokes("escape");
    until(cx, "the page to close", |cx| !reading(cx));
}

/// Started in a theme asked for (`--theme`) with none kept, the picker
/// closed without a choice leaves the app in that theme, not Swarm's.
#[gpui::test]
fn the_picker_closed_keeps_the_theme_asked_for(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (_app, cx) = open((&made, &server.url), 1920., None, cx);
    let swarms = theme_picker::drawn(None).direction;
    let asked = *Direction::ALL.iter().find(|d| **d != swarms).unwrap();
    cx.update(|_, cx| cx.set_global(Theme::new(asked)));
    cx.simulate_keystrokes("ctrl-t");
    shown(cx, "theme-picker");
    cx.simulate_keystrokes("escape");
    gone(cx, "theme-picker");
    assert_eq!(cx.update(|_, cx| theme(cx).direction), asked);
}

/// The note of a zoom says that Ctrl+0 resets it: while it shows, the key
/// does, though the pointer went to what else it would zoom (ahjo-el6b).
#[gpui::test]
fn ctrl_0_resets_what_the_note_says_wherever_the_pointer_is(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let sizes = |cx: &mut VisualTestContext| app.read_with(cx, |a, _| (a.reader_text, a.app_size));
    let point_at = |x: f32, cx: &mut VisualTestContext| {
        cx.simulate_mouse_move(gpui::point(px(x), px(400.)), None, Default::default());
    };
    let (sky, page) = (200., 1300.);
    cx.update(|window, cx| {
        app.update(cx, |a, cx| a.zoom_app(Zoom::Reset, 1, window, cx));
    });
    let usual = tokens::reader::BODY;

    point_at(page, cx);
    cx.simulate_keystrokes("ctrl-=");
    assert_eq!(sizes(cx), (usual + 1., 100));
    point_at(sky, cx);
    cx.simulate_keystrokes("ctrl-0");
    cx.run_until_parked();
    assert_eq!(sizes(cx), (usual, 100), "the page's, which the note named");

    // Both are zoomed, the app last.
    point_at(page, cx);
    cx.simulate_keystrokes("ctrl-=");
    point_at(sky, cx);
    cx.simulate_keystrokes("ctrl-=");
    assert_eq!(sizes(cx), (usual + 1., 105));
    point_at(page, cx);
    cx.simulate_keystrokes("ctrl-0");
    cx.run_until_parked();
    assert_eq!(sizes(cx), (usual + 1., 100), "the app's, named last");
    // That note names nothing to reset, so the key is the pointer's again.
    point_at(page, cx);
    cx.simulate_keystrokes("ctrl-0");
    cx.run_until_parked();
    assert_eq!(sizes(cx), (usual, 100));
}

/// However wide the window, with a page read or not, the actions at the
/// top and what they open stand clear of the search.
#[gpui::test]
fn nothing_covers_the_search(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1920., None, cx);
    let open_page = |cx: &mut VisualTestContext, read: bool| {
        app.update(cx, |a, cx| match read {
            true => a.open(0, cx),
            false => a.close(cx),
        });
    };
    for read in [false, true] {
        open_page(cx, read);
        for w in (800..=1920).step_by(40) {
            cx.simulate_resize(size(px(w as f32), px(768.)));
            cx.run_until_parked();
            let search = shown(cx, "search");
            let actions = shown(cx, "actions");
            assert!(
                !search.intersects(&actions),
                "at {w} px, reading {read}: the actions {actions:?} cover the search {search:?}"
            );
        }
    }
    // The narrowest beside a page: what the folded chip opens stands
    // clear of the search too.
    cx.simulate_resize(size(px(1024.), px(768.)));
    click(cx, "more");
    let menu = shown(cx, "popup");
    let search = shown(cx, "search");
    assert!(
        !search.intersects(&menu),
        "the menu {menu:?} covers the search {search:?}"
    );
}

/// A note shows the close every surface shows, at its card's top right
/// beside its head: it closes the note and only the note, as a press
/// beside the card does, and the page read stays.
#[gpui::test]
fn a_notes_close_closes_the_note_only(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let state = |cx: &mut VisualTestContext| {
        app.read_with(cx, |a, _| (a.note.is_some(), a.reading.is_some()))
    };
    for by_close in [true, false] {
        cx.simulate_keystrokes("ctrl-n");
        let card = shown(cx, "note-card");
        let close = shown(cx, "note-close");
        assert!(
            card.contains(&close.center()) && close.center().x > card.center().x,
            "the close stands in the note's card, on its right: {close:?} in {card:?}"
        );
        assert!(
            close.origin.y - card.origin.y < close.size.height,
            "the close stands at the card's top, beside the head"
        );
        if by_close {
            click(cx, "note-close");
        } else {
            let beside = card.origin - gpui::point(px(10.), px(10.));
            cx.simulate_click(beside, gpui::Modifiers::default());
        }
        gone(cx, "note-card");
        assert_eq!(
            state(cx),
            (false, true),
            "the note closes and the page read stays"
        );
    }
}

/// The inbox's list walks a page at a time, as many rows as it shows less
/// one, its label no row, and Home and End reach its ends.
#[gpui::test]
fn the_inbox_pages_by_what_it_shows(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    for i in 0..40 {
        let text = format!("---\nsummary: Note {i}\n---\n# Note {i:02}\n\nCaught.\n");
        made.put(&format!("{INBOX}/note-{i:02}.md"), &text);
    }
    let (app, cx) = open((&made, &server.url), 1200., None, cx);
    app.update(cx, |a, cx| {
        a.beside_actions(cx, |a, spot, _, cx| a.toggle_inbox(spot, cx))
    });
    shown(cx, "inbox-list");
    cx.run_until_parked();
    let at = |cx: &mut VisualTestContext| {
        app.read_with(cx, |a, _| {
            let rows = a.inbox_rows();
            let child = views::inbox_child(&rows);
            (
                a.inbox,
                rows.len(),
                ahjo_app_kit::widgets::cursor::page_in(&a.inbox_scroll, (0..rows.len()).map(child)),
            )
        })
    };
    let (first, n, page) = at(cx);
    assert_eq!(first, Some(0));
    assert!(
        page > 1 && page + 1 < n,
        "the list shows some of {n} rows: {page}"
    );
    // The rows, all one height, go a row's pitch apart; the label above
    // them is shorter and no row, so it moves the page by nothing.
    let fits = app.read_with(cx, |a, _| {
        let s = &a.inbox_scroll;
        let (row, next) = (s.bounds_for_item(1).unwrap(), s.bounds_for_item(2).unwrap());
        f32::from(s.bounds().size.height) / f32::from(next.top() - row.top())
    });
    assert_eq!(page, (fits.floor() as usize).max(2) - 1, "a page of rows");
    cx.simulate_keystrokes("pagedown");
    assert_eq!(at(cx).0, Some(page), "one page down");
    cx.simulate_keystrokes("end");
    assert_eq!(at(cx).0, Some(n - 1));
    cx.simulate_keystrokes("pageup");
    assert_eq!(at(cx).0, Some(n - 1 - page), "one page up");
    cx.simulate_keystrokes("home");
    assert_eq!(at(cx).0, Some(0));
}

/// The inbox opens from what opened it: the chip pressed, or the actions
/// row for its key. Open, it shows a note caught after it opened.
#[gpui::test]
fn the_inbox_updates_while_open(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let note = |i: usize| {
        let text = format!("---\nsummary: Note {i}\n---\n# Note {i}\n\nCaught.\n");
        made.put(&format!("{INBOX}/note-{i}.md"), &text);
    };
    note(0);
    let (app, cx) = open((&made, &server.url), 1400., None, cx);
    let chip = shown(cx, "inbox");
    click(cx, "inbox");
    shown(cx, "inbox-list");
    let list = shown(cx, "popup");
    assert!(
        (list.top() - chip.bottom()).abs() <= px(1.)
            && list.left() < chip.right()
            && list.right() > chip.left(),
        "{list:?} hangs from the chip {chip:?}"
    );
    let rows = |cx: &mut VisualTestContext| app.read_with(cx, |a, _| a.inbox_rows().len());
    until(cx, "the one note", |cx| rows(cx) == 1);

    // A note caught elsewhere: the open list shows it, and stays open.
    note(1);
    until(cx, "both notes listed", |cx| {
        app.update(cx, |a, cx| a.look_again(cx));
        rows(cx) == 2
    });
    assert!(bounds(cx, "inbox-list").is_some(), "the list stayed open");

    // Its key toggles it, and opens it beside the actions row.
    cx.simulate_keystrokes("ctrl-i");
    gone(cx, "inbox-list");
    cx.simulate_keystrokes("ctrl-i");
    shown(cx, "inbox-list");
    let actions = shown(cx, "actions");
    let list = shown(cx, "popup");
    assert!(
        (list.top() - actions.bottom()).abs() <= px(1.),
        "{list:?} hangs from the actions {actions:?}"
    );
}

/// A page opened, written on and saved, wherever the brain is served.
fn a_page_is_written(made: &Made, at: &str, cx: &mut TestAppContext) {
    let (app, cx) = open((made, at), 1440., Some("sea/tides.md"), cx);
    cx.simulate_keystrokes("ctrl-e");
    let editor = |cx: &mut VisualTestContext| app.read_with(cx, |a, _| a.editing.clone());
    until(cx, "the editor", |cx| editor(cx).is_some());
    cx.simulate_keystrokes("ctrl-end");
    cx.simulate_input("They turn twice a day.");
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "the page in the brain", |_| {
        made.committed("sea/tides.md")
            .contains("They turn twice a day.")
    });
    // Saved, it is written over what was saved, not over what was opened.
    until(cx, "the editor to hear of it", |cx| {
        let editor = editor(cx).expect("the editor stays");
        editor.read_with(cx, |e, _| e.saved_text().contains("twice a day"))
    });
    cx.simulate_input(" Mostly.");
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "the second save in the brain", |_| {
        made.committed("sea/tides.md").contains("a day. Mostly.")
    });
}

#[gpui::test]
fn a_page_is_written_on_its_own_server(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    a_page_is_written(&made, &server.url, cx);
}

#[gpui::test]
fn a_page_is_written_through_swarms_node(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    drop(server);
    let node = made.serve_through_node();
    a_page_is_written(&made, &node.url, cx);
}

/// Someone else changed the page while it was written here: the first save
/// says so and writes nothing, the second writes over theirs.
#[gpui::test]
fn a_page_changed_meanwhile_is_not_written_over_unasked(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    cx.simulate_keystrokes("ctrl-e");
    until(cx, "the editor", |cx| {
        app.read_with(cx, |a, _| a.editing.is_some())
    });
    cx.simulate_keystrokes("ctrl-end");
    cx.simulate_input("Mine.");
    made.put("sea/tides.md", "# Tides\n\nTheirs.\n");
    cx.simulate_keystrokes("ctrl-s");
    let editor = app.read_with(cx, |a, _| a.editing.clone().unwrap());
    until(cx, "the save to be refused", |cx| {
        editor.read_with(cx, |e, _| e.refused().is_some())
    });
    let why = editor.read_with(cx, |e, _| e.refused().unwrap().to_owned());
    assert!(
        why.contains("changed in the brain since you began"),
        "{why}"
    );
    assert_eq!(made.committed("sea/tides.md"), "# Tides\n\nTheirs.\n");
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "mine over theirs", |_| {
        made.committed("sea/tides.md").contains("Mine.")
    });
}

/// The editor of sea/tides.md, the caret at the end of its text.
fn writing(app: &Entity<BrainApp>, cx: &mut VisualTestContext) -> Entity<Editor> {
    cx.simulate_keystrokes("ctrl-e");
    until(cx, "the editor", |cx| {
        app.read_with(cx, |a, _| a.editing.is_some())
    });
    cx.simulate_keystrokes("ctrl-end");
    app.read_with(cx, |a, _| a.editing.clone().unwrap())
}

fn tides_draft(made: &Made) -> Option<editor::Draft> {
    editor::read_draft(&made.cache(), "sea/tides.md")
}

/// The page closed while its save runs, with more written since: what was
/// saved is in the brain, and the rest is a draft to write on.
#[gpui::test]
fn a_page_left_while_it_saves_keeps_what_was_written_since(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let editor = writing(&app, cx);
    cx.simulate_input("Saved.");
    // In one go, so that the save cannot end in between.
    cx.update(|window, cx| {
        let code = editor.read(cx).code.clone();
        editor.update(cx, |e, cx| e.save(cx));
        code.update(cx, |c, cx| {
            let end = c.text().len();
            c.replace_all(&[end..end], " Since.", cx);
        });
        app.update(cx, |a, cx| a.stop_editing(cx));
        assert!(editor.read(cx).is_saving());
        window.refresh();
    });
    drop(editor);
    let draft = tides_draft(&made).expect("a draft while the save runs");
    assert!(draft.text.contains("Saved. Since."), "{draft:?}");
    until(cx, "the save to end", |cx| {
        app.read_with(cx, |a, _| a.leaving.is_empty())
    });
    let saved = made.committed("sea/tides.md");
    assert!(
        saved.contains("Saved.") && !saved.contains("Since."),
        "{saved}"
    );
    until(cx, "the draft to be from what was saved", |_| {
        tides_draft(&made).is_some_and(|d| d.base == saved && d.text.contains("Saved. Since."))
    });
}

/// A save refused because the page changed, and the page closed: the draft
/// opened again still says so, and is not written over theirs unasked.
#[gpui::test]
fn a_draft_refused_once_is_refused_again_when_it_comes_back(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let refused = |editor: &Entity<Editor>, cx: &mut VisualTestContext| {
        cx.simulate_keystrokes("ctrl-s");
        until(cx, "the save to be refused", |cx| {
            editor.read_with(cx, |e, _| e.refused().is_some())
        });
        assert_eq!(made.committed("sea/tides.md"), "# Tides\n\nTheirs.\n");
    };
    let editor = writing(&app, cx);
    let begun = editor.read_with(cx, |e, _| e.saved_text().to_owned());
    cx.simulate_input("Mine.");
    made.put("sea/tides.md", "# Tides\n\nTheirs.\n");
    refused(&editor, cx);
    app.update(cx, |a, cx| a.stop_editing(cx));
    drop(editor);
    cx.run_until_parked();
    let draft = tides_draft(&made).expect("the draft");
    assert_eq!(draft.base, begun, "begun from the page before theirs");

    let editor = writing(&app, cx);
    refused(&editor, cx);
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "mine over theirs", |_| {
        made.committed("sea/tides.md").contains("Mine.")
    });
}

/// The note on screen, the caret at the end of its text.
fn noting(app: &Entity<BrainApp>, cx: &mut VisualTestContext) -> Entity<Editor> {
    shown(cx, "note-card");
    cx.simulate_keystrokes("ctrl-end");
    app.read_with(cx, |a, _| a.note.clone().unwrap())
}

/// A note that somebody else changed is written over theirs by the user's
/// own save only, never by closing it.
#[gpui::test]
fn a_note_changed_meanwhile_is_not_written_over_by_closing_it(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let path = format!("{INBOX}/rope.md");
    let theirs = "# Rope\n\nTheirs.\n";
    made.put(&path, "# Rope\n\nOld.\n");
    let (app, cx) = open((&made, &server.url), 1440., None, cx);
    app.update_in(cx, |a, window, cx| {
        a.open_note_at(path.clone(), None, window, cx)
    });
    let note = noting(&app, cx);
    cx.simulate_input("Mine.");
    made.put(&path, theirs);
    // Closed, it is not filed, and comes back; closed again, neither.
    for _ in 0..2 {
        cx.simulate_keystrokes("escape");
        until(cx, "the note to be kept", |cx| {
            app.read_with(cx, |a, _| !a.held.is_empty() && a.filing.is_empty())
        });
        assert_eq!(made.committed(&path), theirs);
        cx.simulate_keystrokes("ctrl-n");
        assert_eq!(noting(&app, cx), note);
    }
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "mine over theirs", |_| {
        made.committed(&path).contains("Mine.")
    });
}

/// What is written in a note while it is filed is filed too, when the note
/// is closed before that ends.
#[gpui::test]
fn a_note_closed_while_it_is_filed_is_filed_whole(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., None, cx);
    cx.simulate_keystrokes("ctrl-n");
    let note = noting(&app, cx);
    cx.simulate_input("Splices hold.");
    app.update_in(cx, |a, window, cx| {
        let code = note.read(cx).code.clone();
        note.update(cx, |e, cx| e.save(cx));
        code.update(cx, |c, cx| {
            let end = c.text().len();
            c.replace_all(&[end..end], " Mostly.", cx);
        });
        a.leave_note(window, cx);
        assert_eq!(a.filing.len(), 1);
    });
    until(cx, "the note to be filed", |cx| {
        app.read_with(cx, |a, _| a.filing.is_empty())
    });
    let path = note.read_with(cx, |e, _| e.path().to_owned());
    let filed = made.committed(&path);
    assert!(filed.contains("Splices hold. Mostly."), "{filed}");
}

/// Presses Ctrl+S and waits for what it comes to.
fn saves(ed: &Entity<Editor>, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "the save to end", |cx| {
        ed.read_with(cx, |e, _| !e.is_saving())
    });
}

/// What was written in a page that somebody took out meanwhile comes back
/// with Ctrl+N, and is a new page only when saved after that was said.
#[gpui::test]
fn what_was_written_in_a_page_taken_out_meanwhile_comes_back(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    // Also where no inbox takes notes.
    made.put("brain.toml", "");
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let editor = writing(&app, cx);
    cx.simulate_input("Mine.");
    made.take("sea/tides.md");
    app.update(cx, |a, cx| {
        editor.update(cx, |e, cx| e.save(cx));
        a.stop_editing(cx);
    });
    until(cx, "the save to end", |cx| {
        app.read_with(cx, |a, _| a.leaving.is_empty())
    });
    editor.read_with(cx, |e, _| assert!(e.is_gone()));
    cx.simulate_keystrokes("ctrl-n");
    let back = noting(&app, cx);
    back.read_with(cx, |e, cx| assert!(e.text(cx).contains("Mine.")));
    cx.simulate_keystrokes("escape");
    gone(cx, "note-card");
    cx.simulate_keystrokes("ctrl-n");
    assert_eq!(noting(&app, cx), back);
    let is_there = || made.pages().join("sea/tides.md").exists();
    saves(&back, cx);
    back.read_with(cx, |e, _| assert!(e.is_gone()));
    assert!(!is_there(), "it is said first");
    saves(&back, cx);
    let page = made.committed("sea/tides.md");
    assert!(page.contains("Mine.") && page.contains("summary: What we know of Tides"));
}

/// A page that is gone as the brain is read again takes its editor with it,
/// and what was written there comes back.
#[gpui::test]
fn a_page_taken_out_while_it_is_written_leaves_its_text(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    writing(&app, cx);
    cx.simulate_input("Mine.");
    made.take("sea/tides.md");
    until(cx, "the page to be gone here too", |cx| {
        app.update(cx, |a, cx| {
            a.look_again(cx);
            a.reading.is_none()
        })
    });
    app.read_with(cx, |a, _| assert!(a.editing.is_none()));
    cx.simulate_keystrokes("ctrl-n");
    let back = noting(&app, cx);
    back.read_with(cx, |e, cx| assert!(e.text(cx).contains("Mine.")));
}

/// A note that an agent filed elsewhere while it was written is not made
/// again by closing it, in this run or the next; and it does not stand in
/// the way of another.
#[gpui::test]
fn a_note_taken_out_meanwhile_is_not_made_again_by_closing_it(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let path = format!("{INBOX}/rope.md");
    made.put(&path, "# Rope\n\nOld.\n");
    let is_there = || made.pages().join(format!("{INBOX}/rope.md")).exists();
    let left = |app: &Entity<BrainApp>, cx: &mut VisualTestContext| {
        cx.simulate_keystrokes("escape");
        until(cx, "the note to be kept", |cx| {
            app.read_with(cx, |a, _| a.held.len() == 1 && a.filing.is_empty())
        });
        assert!(!is_there());
    };
    let (app, cx1) = open((&made, &server.url), 1440., None, cx);
    app.update_in(cx1, |a, window, cx| {
        a.open_note_at(path.clone(), None, window, cx)
    });
    noting(&app, cx1);
    cx1.simulate_input("Mine.");
    made.take(&path);
    left(&app, cx1);
    cx1.simulate_keystrokes("ctrl-n");
    noting(&app, cx1);
    cx1.simulate_keystrokes("ctrl-n");
    let other = noting(&app, cx1);
    cx1.simulate_input("Another.");
    let text = other.read_with(cx1, |e, cx| e.text(cx));
    assert!(
        text.contains("Another.") && !text.contains("Mine."),
        "{text}"
    );
    drop((app, other));

    let (app, cx) = open((&made, &server.url), 1440., None, cx);
    // The list kept from before may still have it.
    until(cx, "the page to be known as gone", |cx| {
        // The wait before the rest is asked for is on the test's clock.
        if app.read_with(cx, |a, _| a.news.partial.is_some()) {
            cx.executor().advance_clock(STILL_READING);
        }
        app.read_with(cx, |a, _| {
            let data = a.data.as_ref();
            a.news.partial.is_none() && data.is_some_and(|d| d.corpus.by_path(&path).is_none())
        })
    });
    cx.simulate_keystrokes("ctrl-n");
    let back = noting(&app, cx);
    back.read_with(cx, |e, cx| assert!(e.text(cx).contains("Mine.")));
    left(&app, cx);
}

/// Ctrl+N on each note that was kept comes to the next, and then to a new
/// one.
#[gpui::test]
fn notes_kept_are_each_offered_once_and_then_a_new_one(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let notes = ["rope", "tar", "wax"].map(|name| format!("{INBOX}/{name}.md"));
    for path in &notes {
        made.put(path, "# Old\n\nOld.\n");
    }
    let (app, cx) = open((&made, &server.url), 1440., None, cx);
    for (n, path) in notes.iter().enumerate() {
        app.update_in(cx, |a, window, cx| {
            a.open_note_at(path.clone(), None, window, cx)
        });
        noting(&app, cx);
        cx.simulate_input(&format!("Mine {n}."));
        made.take(path);
        cx.simulate_keystrokes("escape");
        until(cx, "the note to be kept", |cx| {
            app.read_with(cx, |a, _| a.held.len() == n + 1)
        });
    }
    for _ in 0..2 {
        for n in [2, 1, 0] {
            cx.simulate_keystrokes("ctrl-n");
            let text = noting(&app, cx).read_with(cx, |e, cx| e.text(cx));
            assert!(text.contains(&format!("Mine {n}.")), "{n}: {text}");
            until(cx, "the one before to be kept again", |cx| {
                app.read_with(cx, |a, _| a.held.len() == 2)
            });
        }
        cx.simulate_keystrokes("ctrl-n");
        let text = noting(&app, cx).read_with(cx, |e, cx| e.text(cx));
        assert!(!text.contains("Mine"), "{text}");
        cx.simulate_keystrokes("escape");
        gone(cx, "note-card");
        until(cx, "all to be kept", |cx| {
            app.read_with(cx, |a, _| a.held.len() == 3)
        });
        // Those stood on last are the newest now.
        app.update(cx, |a, _| a.held.reverse());
    }
}

/// What was typed last is kept when the window closes at once.
#[gpui::test]
fn closing_the_window_keeps_what_was_just_typed(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    writing(&app, cx);
    cx.simulate_input("Last words.");
    assert!(cx.simulate_close());
    let draft = tides_draft(&made).expect("a draft");
    assert!(draft.text.contains("Last words."), "{draft:?}");
}

/// A page has one editor and so one draft, whichever way it is opened.
#[gpui::test]
fn a_note_kept_is_the_one_written_when_its_page_is(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let path = format!("{INBOX}/rope.md");
    made.put(&path, "# Rope\n\nOld.\n");
    let (app, cx) = open((&made, &server.url), 1440., Some(&path), cx);
    app.update_in(cx, |a, window, cx| {
        a.open_note_at(path.clone(), None, window, cx)
    });
    let note = noting(&app, cx);
    cx.simulate_input("Mine.");
    made.put(&path, "# Rope\n\nTheirs.\n");
    cx.simulate_keystrokes("escape");
    until(cx, "the note to be kept", |cx| {
        app.read_with(cx, |a, _| !a.held.is_empty())
    });
    cx.simulate_keystrokes("ctrl-e");
    assert_eq!(noting(&app, cx), note);
    app.read_with(cx, |a, _| assert!(a.editing.is_none()));
}

/// Nor has it two when both ways are taken before either was read.
#[gpui::test]
fn a_page_opened_two_ways_at_once_has_one_editor(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let path = format!("{INBOX}/rope.md");
    made.put(&path, "# Rope\n\nOld.\n");
    let (app, cx) = open((&made, &server.url), 1440., Some(&path), cx);
    app.update_in(cx, |a, window, cx| {
        a.edit(window, cx);
        a.open_note_at(path.clone(), None, window, cx);
    });
    until(cx, "an editor", |cx| {
        app.read_with(cx, |a, _| a.editing.is_some() || a.note.is_some())
    });
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        cx.run_until_parked();
        let both = app.read_with(cx, |a, _| a.editing.is_some() && a.note.is_some());
        assert!(!both, "two editors of one page");
    }
}

/// An editor closed while it saves is the page's of its own brain, not of
/// another's that is read next and has a page at that path.
#[gpui::test]
fn a_page_still_saving_in_one_brain_is_not_opened_in_another(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let editor = writing(&app, cx);
    cx.simulate_input("Mine.");
    app.update(cx, |a, cx| {
        editor.update(cx, |e, cx| e.save(cx));
        a.stop_editing(cx);
        let here = a.brain.clone();
        let other = Remote {
            name: "rig".into(),
            url: "http://rig.example.invalid:7330".into(),
        };
        a.brain = Brain::new(Some(other), &a.node, a.cache.as_deref());
        assert!(a.take_left("sea/tides.md", cx).is_none());
        a.brain = here;
        assert_eq!(a.take_left("sea/tides.md", cx), Some(editor.clone()));
    });
}

/// With its home away the app shows what it read, says so and writes
/// nothing; a start meanwhile shows the same; with the home back it is
/// written again.
#[gpui::test]
fn a_brain_that_is_away_is_read_only(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let at = server.url.clone();
    let (app, _) = open((&made, &at), 1440., Some("sea/tides.md"), cx);
    until_kept(&made);
    drop(app);
    drop(server);

    let (app, cx) = open((&made, &at), 1440., Some("sea/tides.md"), cx);
    until(cx, "the app to find it away", |cx| {
        app.read_with(cx, |a, _| a.away_from.is_some())
    });
    let says = app.read_with(cx, |a, _| a.source_label());
    assert_eq!(says, "The brain, as last read");
    shown(cx, "from");
    for key in ["ctrl-e", "ctrl-n"] {
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
        let writes = app.read_with(cx, |a, _| a.editing.is_some() || a.note.is_some());
        assert!(!writes, "{key} opened what cannot be saved");
    }

    let _server = made.serve();
    app.update(cx, |a, cx| a.look_again(cx));
    until(cx, "the brain to be back", |cx| {
        app.read_with(cx, |a, _| a.away_from.is_none())
    });
    cx.simulate_keystrokes("ctrl-e");
    until(cx, "the editor", |cx| {
        app.read_with(cx, |a, _| a.editing.is_some())
    });
}

/// Waits until what was read is kept for the next start.
fn until_kept(made: &Made) {
    let deadline = Instant::now() + ahjo_testkit::timeout(std::time::Duration::from_secs(20));
    let shown = made.cache().join("shown");
    while !(made.cache().join("read.json").exists() && shown.exists()) {
        assert!(Instant::now() < deadline, "nothing was kept");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// The foot says of the commits what its home can tell.
#[gpui::test]
fn the_foot_says_whether_commits_are_pushed(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., None, cx);
    let news = |cx: &mut VisualTestContext| app.read_with(cx, |a, _| a.push_words());
    cx.run_until_parked();
    assert_eq!(news(cx), None);
    let nowhere = made.dir.join("nowhere");
    made.git(&["remote", "add", "origin", nowhere.to_str().unwrap()]);
    // Written through the server: it pushes no commit but its own.
    let brain = made.at(&[&server.url]);
    let foam = brain.write("sea/foam.md", "# Foam\n", "Add", Over::Nothing);
    ahjo_app_kit::link::server::runtime()
        .block_on(foam)
        .unwrap();
    until(cx, "the failed push", |cx| {
        app.update(cx, |a, cx| a.look_again(cx));
        news(cx) == Some(("Not pushed", true))
    });
    shown(cx, "pushes");
}

/// A lock that a killed Git left, which brain status names, is said where a
/// failed push is.
#[gpui::test]
fn the_foot_says_that_a_lock_stops_pulls(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let remote = made.dir.join("remote");
    let remote = remote.to_str().unwrap();
    made.git(&["init", "-q", "--bare", remote]);
    made.git(&["remote", "add", "origin", remote]);
    made.git(&["push", "-q", "-u", "origin", "HEAD:main"]);
    let lock = made.pages().join(".git/refs/remotes/origin/main.lock");
    let left = std::fs::File::create(&lock).unwrap();
    let ago = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
    left.set_modified(ago).unwrap();
    let (app, cx) = open((&made, &server.url), 1440., None, cx);
    // The remote is looked at after a commit through the server.
    let brain = made.at(&[&server.url]);
    let foam = brain.write("sea/foam.md", "# Foam\n", "Add", Over::Nothing);
    ahjo_app_kit::link::server::runtime()
        .block_on(foam)
        .unwrap();
    until(cx, "the foot to say that Git's lock blocks pulls", |cx| {
        app.update(cx, |a, cx| a.look_again(cx));
        app.read_with(cx, |a, _| match &a.news.pushes {
            Pushes::Failed(text) | Pushes::Locked(text) => text.contains("main.lock"),
            _ => false,
        })
    });
    shown(cx, "pushes");
}

/// The page Brain was opened on is opened once it comes, also when the brain
/// said before its first page that nothing had changed.
#[gpui::test]
fn the_page_asked_for_waits_for_a_brain_that_has_read_nothing_yet(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., None, cx);
    app.update(cx, |a, cx| {
        let whole = a.pages.take().unwrap();
        (a.data, a.reading) = (None, None);
        a.open_on_arrival = Some("sea/tides.md".into());
        // None of its pages yet, then nothing new, then all of them.
        for (pages, is_whole) in [
            (Some(Pages::default()), false),
            (None, false),
            (Some(Pages::clone(&whole)), true),
        ] {
            let news = News {
                partial: (!is_whole).then(Default::default),
                ..News::default()
            };
            let built = pages.map(|it| (build(&it, &Default::default()), it.into()));
            let brain = a.brain.clone();
            let _ = a.refreshed(&brain, Ok((built, news)), cx);
        }
        let data = a.data.clone().unwrap();
        let read = a.reading.map(|p| data.corpus.pages[p].path.clone());
        assert_eq!(read.as_deref(), Some("sea/tides.md"));
    });
}

/// While a brain is read anew its list comes in parts. A page being written
/// comes back with the part that has it, unless the user has gone on.
#[gpui::test]
fn a_page_not_read_yet_comes_back_unless_the_user_went_on(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let whole = app.read_with(cx, |a, _| Pages::clone(a.pages.as_ref().unwrap()));
    let arrives = |app: &Entity<BrainApp>, cx: &mut VisualTestContext, is_whole: bool| {
        app.update(cx, |a, cx| {
            let mut pages = whole.clone();
            a.news.partial = (!is_whole).then(Default::default);
            if !is_whole {
                pages.all.retain(|page| page.page.path != "sea/tides.md");
            }
            let placement = Default::default();
            a.arrive(build(&pages, &placement), std::sync::Arc::new(pages), cx);
        });
        cx.run_until_parked();
    };
    let reading = |app: &Entity<BrainApp>, cx: &mut VisualTestContext| {
        app.read_with(cx, |a, _| {
            let data = a.data.clone().unwrap();
            a.reading.map(|p| data.corpus.pages[p].path.clone())
        })
    };
    writing(&app, cx);
    cx.simulate_input("Mine.");
    arrives(&app, cx, false);
    assert_eq!(reading(&app, cx), None);
    arrives(&app, cx, true);
    assert_eq!(reading(&app, cx).as_deref(), Some("sea/tides.md"));

    writing(&app, cx);
    arrives(&app, cx, false);
    cx.simulate_keystrokes("ctrl-n");
    let note = noting(&app, cx);
    arrives(&app, cx, true);
    assert_eq!(reading(&app, cx), None);
    cx.simulate_input("Still here.");
    assert!(
        note.read_with(cx, |e, cx| e.text(cx))
            .contains("Still here.")
    );
}

/// A page read: its first heading is its title, once; a link to a page
/// goes by that page's title, lights its star while the pointer is on it
/// and opens it; and what is chosen is copied as Markdown.
#[gpui::test]
fn a_page_is_read_by_its_links(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let reader = app.read_with(cx, |a, _| a.reader.clone());
    let place = |words: &str, cx: &mut VisualTestContext| {
        let mut at = None;
        until(cx, words, |cx| {
            let document = reader.read_with(cx, |r, _| r.document.clone());
            at = document.read_with(cx, |d, _| d.where_is(words));
            at.is_some()
        });
        at.unwrap()
    };
    place("Birch", cx);
    // The sheet comes in from the side.
    held_still(cx, "document");
    let (start, end) = place("Birch", cx);
    let titles = reader.read_with(cx, |r, cx| {
        let d = r.document.read(cx);
        (d.has_title(), d.blocks().len())
    });
    assert_eq!(titles, (true, 2), "a title and a paragraph");

    let none = gpui::Modifiers::none();
    cx.simulate_mouse_down(start, gpui::MouseButton::Left, none);
    cx.simulate_mouse_move(end, gpui::MouseButton::Left, none);
    cx.simulate_mouse_up(end, gpui::MouseButton::Left, none);
    cx.simulate_keystrokes("ctrl-c");
    let copied = cx.update(|_, cx| cx.read_from_clipboard());
    let copied = copied.and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("[[birch]]"));

    let on = gpui::point(start.x + px(4.), start.y);
    cx.simulate_mouse_move(on, None, none);
    cx.run_until_parked();
    let birch = |a: &BrainApp| {
        let pages = &a.data.as_ref().unwrap().corpus.pages;
        pages.iter().position(|p| p.path == "wood/birch.md")
    };
    app.read_with(cx, |a, _| assert_eq!(a.link, birch(a), "its star is lit"));
    cx.simulate_click(on, none);
    until(cx, "the page it leads to", |cx| {
        app.read_with(cx, |a, _| a.reading == birch(a))
    });
}
