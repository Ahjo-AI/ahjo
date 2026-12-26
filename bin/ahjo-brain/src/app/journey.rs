//! Journeys through the window against a brain of the test's own: what
//! opens over the sky closes one at a time, and nothing at the top covers
//! the search, however narrow the window.

use super::*;
use crate::brain::Over;
use crate::brain::made::{INBOX, Made, Server};
use ahjo_app_kit::widgets::merge::Side;
use ahjo_testkit::app::{bounds, click, held_still, until};
use gpui::{TestAppContext, VisualTestContext, size};
use std::time::Duration;

mod at_random;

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

/// The editor of the page read, the caret at the end of its text.
fn writing(app: &Entity<BrainApp>, cx: &mut VisualTestContext) -> Entity<Editor> {
    let ed = reading_in(app, cx);
    until(cx, "a page to type in", |cx| {
        ed.read_with(cx, |ed, _| ed.lock().is_none())
    });
    cx.simulate_keystrokes("e ctrl-end");
    ed
}

/// The editor of the page read, once it has come.
fn reading_in(app: &Entity<BrainApp>, cx: &mut VisualTestContext) -> Entity<Editor> {
    until(cx, "the page to come", |cx| {
        app.read_with(cx, |a, _| a.editing.is_some())
    });
    cx.run_until_parked();
    app.read_with(cx, |a, _| a.editing.clone().unwrap())
}

/// Leaves the page read for the one at `path`.
fn turns_to(app: &Entity<BrainApp>, path: &str, cx: &mut VisualTestContext) {
    app.update(cx, |a, cx| {
        let p = a.data.as_ref().unwrap().corpus.by_path(path).unwrap();
        a.open(p, cx);
    });
}

fn until_saved(app: &Entity<BrainApp>, cx: &mut VisualTestContext) {
    until(cx, "the saves to end", |cx| {
        app.read_with(cx, |a, _| a.leaving.is_empty() && a.filing.is_empty())
    });
}

/// Types ` words` at the end of the page of `ed`, as one step, without the
/// keyboard.
fn put_in(ed: &Entity<Editor>, words: &str, cx: &mut App) {
    let document = ed.read(cx).paper.document.clone();
    let text = format!("{}{words}", document.read(cx).text().trim_end());
    document.update(cx, |d, cx| d.change_to(&text, None, cx));
}

/// A page typed in and left is one commit, wherever the brain is served;
/// typed in again it is one more, over what was saved.
fn a_page_is_written(made: &Made, at: &str, cx: &mut TestAppContext) {
    let (app, cx) = open((made, at), 1440., Some("sea/tides.md"), cx);
    writing(&app, cx);
    for words in ["They turn", " twice", " a day."] {
        cx.simulate_input(words);
        // A pause keeps a draft, and commits nothing.
        cx.executor().advance_clock(Duration::from_secs(1));
        until(cx, "the draft", |_| {
            tides_draft(made).is_some_and(|d| d.text.contains(words))
        });
    }
    assert_eq!(made.commits("sea/tides.md"), 1);
    turns_to(&app, "sea/kelp.md", cx);
    until_saved(&app, cx);
    let saved = made.committed("sea/tides.md");
    assert!(saved.contains("They turn twice a day."), "{saved}");
    assert_eq!(made.commits("sea/tides.md"), 2);
    assert_eq!(tides_draft(made), None);

    turns_to(&app, "sea/tides.md", cx);
    writing(&app, cx);
    cx.simulate_input(" Mostly.");
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "the second save in the brain", |_| {
        made.committed("sea/tides.md").contains("a day. Mostly.")
    });
    assert_eq!(made.commits("sea/tides.md"), 3);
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
    let node = made.serve_as_before();
    a_page_is_written(&made, &node.url, cx);
}

/// A page clicked into and left, or typed in and undone, is not saved; nor
/// is there a draft of it.
#[gpui::test]
fn a_page_left_as_it_was_saves_nothing(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    // A save would write the day into it.
    let dated = made.committed("sea/tides.md");
    let dated = dated.replacen("---\n", "---\nupdated: 2020-01-01\n", 1);
    made.put("sea/tides.md", &dated);
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let ed = reading_in(&app, cx);
    held_still(cx, "document");
    let document = ed.read_with(cx, |ed, _| ed.paper.document.clone());
    let (at, _) = document.read_with(cx, |d, _| {
        d.where_is("What we").or(d.where_is("See ")).unwrap()
    });
    cx.simulate_click(at, gpui::Modifiers::none());
    cx.simulate_keystrokes("right left ctrl-s");
    ed.read_with(cx, |ed, _| assert!(!ed.is_saving()));
    cx.simulate_input("Not this.");
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.simulate_keystrokes("ctrl-z ctrl-z ctrl-z");
    ed.read_with(cx, |ed, cx| assert!(!ed.unsaved(cx), "{}", ed.text(cx)));
    turns_to(&app, "sea/kelp.md", cx);
    until_saved(&app, cx);
    cx.run_until_parked();
    assert_eq!(made.committed("sea/tides.md"), dated);
    assert_eq!(tides_draft(&made), None);
}

/// A page that is all header, and an empty one, have a place to type.
#[gpui::test]
fn a_page_with_no_words_is_typed_in(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let bare = "---\nsummary: Nothing yet\n---\n";
    let pages = [("sea/bare.md", bare), ("sea/empty.md", "")];
    for (path, text) in pages {
        made.put(path, text);
    }
    let (app, cx) = open((&made, &server.url), 1440., None, cx);
    for (path, text) in pages {
        turns_to(&app, path, cx);
        reading_in(&app, cx);
        // A press far under where the words would stand.
        let sheet = held_still(cx, "editor");
        let low = gpui::point(sheet.center().x, sheet.bottom() - px(40.));
        cx.simulate_click(low, gpui::Modifiers::none());
        cx.simulate_input("Words.");
        turns_to(&app, "sea/kelp.md", cx);
        until_saved(&app, cx);
        let saved = made.committed(path);
        assert!(
            saved.starts_with(text) && saved.trim_end().ends_with("Words."),
            "{saved:?}"
        );
    }
}

/// That a page has no words is said on the line where they are typed, until
/// the first of them.
#[gpui::test]
fn a_page_says_that_it_has_no_words_where_they_go(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    made.put("sea/bare.md", "---\nsummary: Nothing yet\n---\n");
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/bare.md"), cx);
    let ed = writing(&app, cx);
    let says = held_still(cx, "no-words");
    let caret = ed.read_with(cx, |ed, cx| ed.paper.document.read(cx).caret().unwrap());
    assert!(says.contains(&caret.center()), "{says:?}, {caret:?}");
    cx.simulate_input("A");
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("no-words"), None);
}

/// A save that failed is told of by the title at the top of the page.
#[gpui::test]
fn a_page_not_saved_is_named_as_its_top_names_it(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    for path in ["sea/bare.md", "notes/_inbox/bare.md"] {
        made.put(path, "---\nsummary: Nothing yet\n---\n");
        let (app, cx) = open((&made, &server.url), 1440., Some(path), cx);
        writing(&app, cx);
        cx.simulate_input("It has words, and leads [[nowhere]].");
        turns_to(&app, "sea/kelp.md", cx);
        until_saved(&app, cx);
        let said = app.read_with(cx, |a, cx| {
            a.frame.read(cx).status_shown().unwrap().text.clone()
        });
        assert_eq!(
            said,
            "bare was not saved. Your text is kept: open the page."
        );
    }
}

/// Two brackets typed as words and never closed do not keep a page from the
/// brain, which looks for the end of a link lines on.
#[gpui::test]
fn brackets_left_open_are_plain_letters(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let ed = writing(&app, cx);
    cx.simulate_input(" Not [[a link");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("See [[birch]] and [[ke");
    saves(&ed, cx);
    let saved = made.committed("sea/tides.md");
    assert!(
        saved.ends_with("[[kelp]]. Not [\\[a link\n\nSee [[birch]] and [\\[ke\n"),
        "{saved}"
    );
    // A page can still be picked for the last ones.
    cx.simulate_input("l");
    shown(cx, "picks");
    cx.simulate_keystrokes("enter");
    saves(&ed, cx);
    let saved = made.committed("sea/tides.md");
    assert!(saved.ends_with("See [[birch]] and [[kelp]]\n"), "{saved}");
}

/// Agents read the brain and not a draft: a page left open in a window that
/// is not used comes to the brain, once.
#[gpui::test]
fn a_page_left_open_in_the_background_is_saved_once(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let ed = writing(&app, cx);
    cx.simulate_input("Mine.");
    cx.deactivate_window();
    cx.executor().advance_clock(UNATTENDED / 2);
    cx.run_until_parked();
    assert!(!ed.read_with(cx, |ed, _| ed.is_saving()), "not at once");
    cx.executor().advance_clock(UNATTENDED);
    until(cx, "the page in the brain", |_| {
        made.committed("sea/tides.md").contains("Mine.")
    });
    until(cx, "the save to end", |cx| {
        ed.read_with(cx, |ed, cx| !ed.is_saving() && !ed.unsaved(cx))
    });
    cx.executor().advance_clock(UNATTENDED * 3);
    cx.run_until_parked();
    assert_eq!(made.commits("sea/tides.md"), 2);
}

/// Somebody else changed the page while it was typed in here: both texts
/// are shown, and no Ctrl+S writes over theirs before a side is picked.
#[gpui::test]
fn a_page_changed_meanwhile_is_not_written_over(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let ed = writing(&app, cx);
    cx.simulate_input(" Mine.");
    let mine = ed.read_with(cx, |ed, cx| ed.text(cx).to_owned());
    let theirs = made
        .committed("sea/tides.md")
        .replace("[[kelp]].", "[[kelp]]. Theirs.");
    made.put("sea/tides.md", &theirs);
    for _ in 0..3 {
        saves(&ed, cx);
        shown(cx, "both");
        assert_eq!(made.committed("sea/tides.md"), theirs);
    }
    // Back to the words, and to both again.
    cx.simulate_keystrokes("escape");
    shown(cx, "show-both");
    ed.read_with(cx, |ed, cx| assert_eq!(ed.text(cx), mine));
    saves(&ed, cx);
    click(cx, "keep-mine-1");
    click(cx, "conflict-both");
    until(cx, "mine in the brain", |_| {
        made.committed("sea/tides.md").contains("Mine.")
    });
}

/// Somebody else changes the title of the page at tides while it is typed
/// in here, and puts a paragraph under it.
fn retitled(made: &Made) -> String {
    let theirs = made
        .committed("sea/tides.md")
        .replace("# Tides\n", "# The tides\n\nTheirs.\n");
    made.put("sea/tides.md", &theirs);
    theirs
}

/// What somebody else changed in other lines is saved together with what is
/// typed here, and nobody is asked. The caret and the steps to undo stay,
/// and undoing never takes theirs out.
#[gpui::test]
fn other_lines_changed_meanwhile_are_saved_together(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let ed = writing(&app, cx);
    cx.simulate_input(" Mine.");
    cx.executor().advance_clock(Duration::from_secs(1));
    let theirs = retitled(&made);
    let says = |cx: &mut VisualTestContext| ed.read_with(cx, |ed, cx| ed.status(cx).to_string());
    saves(&ed, cx);
    let both = theirs.replace("[[kelp]].", "[[kelp]]. Mine.");
    assert_eq!(made.committed("sea/tides.md"), both);
    ed.read_with(cx, |ed, cx| assert_eq!(ed.text(cx), both));
    assert_eq!(says(cx), "Saved, with 2 lines somebody else changed");
    // Said once.
    cx.simulate_input(" More.");
    saves(&ed, cx);
    assert_eq!(says(cx), "Saved");
    let more = both.replace("Mine.", "Mine. More.");
    assert_eq!(made.committed("sea/tides.md"), more);
    // Changed again, with nothing to save here: it comes in as well.
    let theirs = theirs.replace("# The tides", "# All tides");
    made.put("sea/tides.md", &more.replace("# The tides", "# All tides"));
    app.update(cx, |a, cx| a.look_again(cx));
    until(cx, "their title", |cx| {
        ed.read_with(cx, |ed, cx| ed.text(cx).contains("# All tides"))
    });
    cx.simulate_input(" End.");
    ed.read_with(cx, |ed, cx| {
        assert!(ed.text(cx).contains("Mine. More. End."))
    });
    // Back to before anything was typed.
    cx.simulate_keystrokes("ctrl-z ctrl-z ctrl-z ctrl-z ctrl-z ctrl-z ctrl-z");
    ed.read_with(cx, |ed, cx| assert_eq!(ed.text(cx), theirs));
    turns_to(&app, "sea/kelp.md", cx);
    until_saved(&app, cx);
    assert_eq!(made.committed("sea/tides.md"), theirs);
}

/// So it is when the page is left, and said; and when the app closes.
#[gpui::test]
fn other_lines_changed_are_saved_together_also_after_leaving(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    writing(&app, cx);
    cx.simulate_input(" Mine.");
    let begun = made.committed("sea/tides.md");
    let theirs = retitled(&made);
    turns_to(&app, "sea/kelp.md", cx);
    until_saved(&app, cx);
    let both = theirs.replace("[[kelp]].", "[[kelp]]. Mine.");
    assert_eq!(made.committed("sea/tides.md"), both);
    assert_eq!(tides_draft(&made), None);
    let said = app.read_with(cx, |a, cx| a.frame.read(cx).toast.clone().unwrap().text);
    assert_eq!(said, "Saved: The tides, with 2 lines somebody else changed");

    // Closed, the app does nothing more itself.
    made.put("sea/tides.md", &begun);
    turns_to(&app, "sea/tides.md", cx);
    until(cx, "the page as it was", |cx| {
        app.read_with(cx, |a, cx| {
            (a.editing.as_ref()).is_some_and(|ed| ed.read(cx).text(cx) == begun)
        })
    });
    writing(&app, cx);
    cx.simulate_input(" Mine.");
    retitled(&made);
    assert!(cx.simulate_close());
    app.read_with(cx, |a, _| a.saves.wait(LAST_SAVES));
    assert_eq!(made.committed("sea/tides.md"), both);
    assert_eq!(tides_draft(&made), None);
}

/// So it is with what a crash left.
#[gpui::test]
fn what_a_crash_left_is_put_together_with_theirs(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let begun = made.committed("sea/tides.md");
    let left = Draft {
        path: "sea/tides.md".into(),
        text: begun.replace("[[kelp]].", "[[kelp]]. Mine."),
        base: begun,
        version: Some("an older one".into()),
        goes_by_itself: true,
    };
    let theirs = retitled(&made);
    draft::keep_draft(&made.cache(), &left).unwrap();
    let (app, cx) = open((&made, &server.url), 1440., None, cx);
    until(cx, "the draft to go", |_| tides_draft(&made).is_none());
    until_saved(&app, cx);
    let both = theirs.replace("[[kelp]].", "[[kelp]]. Mine.");
    assert_eq!(made.committed("sea/tides.md"), both);
}

/// What is typed while a save finds theirs goes on over the two together;
/// typed in the same line as theirs, it is asked about.
#[gpui::test]
fn what_is_typed_while_the_two_are_put_together_stays(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let ed = writing(&app, cx);
    cx.simulate_input(" Mine.");
    let theirs = retitled(&made);
    // In one go, so that the save cannot end in between.
    app.update(cx, |_, cx| {
        ed.update(cx, |ed, cx| ed.save(cx));
        let document = ed.read(cx).paper.document.clone();
        let text = document.read(cx).text().replace("Mine.", "Mine. Since.");
        document.update(cx, |d, cx| d.change_to(&text, None, cx));
        assert!(ed.read(cx).is_saving());
    });
    until(cx, "the save to end", |cx| {
        ed.read_with(cx, |ed, _| !ed.is_saving())
    });
    let both = theirs.replace("[[kelp]].", "[[kelp]]. Mine. Since.");
    ed.read_with(cx, |ed, cx| assert_eq!(ed.text(cx), both));
    saves(&ed, cx);
    assert_eq!(made.committed("sea/tides.md"), both);

    let theirs = both.replace("# The tides", "# All tides");
    made.put("sea/tides.md", &theirs);
    cx.simulate_input(" End.");
    app.update(cx, |_, cx| {
        ed.update(cx, |ed, cx| ed.save(cx));
        let document = ed.read(cx).paper.document.clone();
        let text = document
            .read(cx)
            .text()
            .replace("# The tides", "# My tides");
        document.update(cx, |d, cx| d.change_to(&text, None, cx));
    });
    until(cx, "the save to end", |cx| {
        ed.read_with(cx, |ed, _| !ed.is_saving())
    });
    shown(cx, "both");
    let saved = made.committed("sea/tides.md");
    assert_eq!(saved, theirs.replace("Since.", "End. Since."));
    ed.read_with(cx, |ed, cx| assert!(ed.text(cx).contains("# My tides")));
}

/// Where both changed the same line, Save both puts the text together as
/// the user picked. That undone, theirs is still not written over.
#[gpui::test]
fn both_texts_are_put_together_and_that_can_be_undone(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let ed = writing(&app, cx);
    let theirs_too = || {
        let text = made.committed("sea/tides.md");
        made.put("sea/tides.md", &text.replace("See [[", "They see [["));
    };
    cx.simulate_input(" Mine.");
    theirs_too();
    saves(&ed, cx);
    shown(cx, "both");
    shown(cx, "merge-legend");
    click(cx, "keep-theirs-1");
    click(cx, "conflict-both");
    until(cx, "the save to end", |cx| {
        ed.read_with(cx, |ed, cx| !ed.is_saving() && !ed.unsaved(cx))
    });
    let both = made.committed("sea/tides.md");
    assert!(both.contains("They see") && !both.contains("Mine."));
    cx.simulate_keystrokes("ctrl-z");
    ed.read_with(cx, |ed, cx| assert!(ed.text(cx).contains("Mine.")));
    saves(&ed, cx);
    shown(cx, "both");
    assert_eq!(made.committed("sea/tides.md"), both);

    // Also when other lines were changed after that, and all is undone.
    // Ctrl+S is Save both here, and the keys go on in the words.
    click(cx, "keep-theirs-1");
    saves(&ed, cx);
    let theirs = retitled(&made);
    cx.simulate_input(" End.");
    saves(&ed, cx);
    let saved = made.committed("sea/tides.md");
    assert!(saved.contains("# The tides") && saved.contains(" End."));
    for _ in 0..6 {
        if !ed.read_with(cx, |ed, cx| ed.text(cx).contains("Mine.")) {
            cx.simulate_keystrokes("ctrl-z");
        }
    }
    ed.read_with(cx, |ed, cx| assert!(ed.text(cx).contains("Mine.")));
    saves(&ed, cx);
    shown(cx, "both");
    let saved = made.committed("sea/tides.md");
    assert!(
        saved.contains("They see") && saved.contains("Theirs."),
        "{saved}, {theirs}"
    );
}

/// Save both, undone before that save has ended: what the brain has of
/// theirs by then stays.
#[gpui::test]
fn save_both_undone_while_it_saves_keeps_theirs(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (_app, ed, cx) = a_clash_in_the_second_line((&made, &server), cx);
    cx.simulate_keystrokes("escape");
    caret_after(&ed, "One", cx);
    cx.simulate_input(" too");
    saves(&ed, cx);
    click(cx, "keep-theirs-3");
    // In one go, so that the save cannot end in between.
    ed.update(cx, |ed, cx| {
        ed.save(cx);
        assert!(ed.is_saving() && ed.text(cx).contains("Two theirs."));
        let document = ed.paper.document.clone();
        document.update(cx, |d, cx| d.undo(true, cx));
        let text = ed.text(cx);
        assert!(
            text.contains("Two mine.") && text.contains("Four theirs."),
            "{text}"
        );
    });
    until(cx, "the save to end", |cx| {
        ed.read_with(cx, |ed, _| !ed.is_saving())
    });
    let saved = made.committed("sea/tides.md");
    assert!(
        saved.contains("One too.") && saved.contains("Two theirs."),
        "{saved}"
    );
    ed.update_in(cx, |ed, window, cx| ed.focus(window, cx));
    saves(&ed, cx);
    shown(cx, "both");
    assert_eq!(made.committed("sea/tides.md"), saved);
}

/// What was typed in the Markdown view and saved with theirs, undone in the
/// page: theirs stays, and the undoing is saved.
#[gpui::test]
fn undone_after_the_markdown_view_theirs_stays(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let ed = writing(&app, cx);
    cx.simulate_keystrokes("ctrl-e ctrl-end");
    cx.simulate_input("Mine.");
    let theirs = retitled(&made);
    saves(&ed, cx);
    let both = made.committed("sea/tides.md");
    assert!(both.contains("Mine.") && both.contains("Theirs."), "{both}");
    cx.simulate_keystrokes("ctrl-e ctrl-z");
    ed.read_with(cx, |ed, cx| {
        assert!(!ed.text(cx).contains("Mine."));
        assert!(ed.unsaved(cx));
    });
    turns_to(&app, "sea/kelp.md", cx);
    until_saved(&app, cx);
    assert_eq!(made.committed("sea/tides.md"), theirs);
}

/// Theirs that came in while the Markdown is on show is nothing to save once
/// it is put away, and no undoing takes it out.
#[gpui::test]
fn theirs_that_came_into_the_markdown_is_known_when_it_is_put_away(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let ed = writing(&app, cx);
    cx.simulate_keystrokes("ctrl-e");
    let theirs = retitled(&made);
    until(cx, "theirs to come in", |cx| {
        app.update(cx, |a, cx| a.look_again(cx));
        ed.read_with(cx, |ed, cx| ed.text(cx).contains("Theirs."))
    });
    cx.simulate_keystrokes("ctrl-e");
    ed.read_with(cx, |ed, cx| assert!(!ed.unsaved(cx)));
    cx.simulate_keystrokes("ctrl-z");
    ed.read_with(cx, |ed, cx| {
        assert!(ed.text(cx).contains("Theirs."));
        assert!(!ed.unsaved(cx));
    });
    turns_to(&app, "sea/kelp.md", cx);
    until_saved(&app, cx);
    assert_eq!(made.committed("sea/tides.md"), theirs);
}

/// Of a line that both wrote alike, what is on show is what is saved: a word
/// undone here goes, and theirs in other lines stays.
#[gpui::test]
fn a_line_both_wrote_alike_is_saved_as_it_is_shown(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let path = "sea/tides.md";
    made.put(path, "# Tides\n\nOne.\n\nTwo.\n\nThree.\n\nFour.\n");
    let (app, cx) = open((&made, &server.url), 1440., Some(path), cx);
    let ed = writing(&app, cx);
    caret_after(&ed, "Two", cx);
    cx.simulate_input(" mine");
    let theirs = (made.committed(path))
        .replace("Two.", "Two mine.")
        .replace("Four.", "Four theirs.");
    made.put(path, &theirs);
    saves(&ed, cx);
    undone_until(&ed, "mine", false, cx);
    turns_to(&app, "sea/kelp.md", cx);
    until_saved(&app, cx);
    let left = theirs.replace("Two mine.", "Two .");
    assert_eq!(made.committed(path), left);
}

/// The tides in four lines, two of which somebody else changes while the
/// second is typed in here: the editor, with the caret after what was typed.
fn a_clash_in_the_second_line<'a>(
    (made, server): (&Made, &Server),
    cx: &'a mut TestAppContext,
) -> (Entity<BrainApp>, Entity<Editor>, &'a mut VisualTestContext) {
    let path = "sea/tides.md";
    made.put(path, "# Tides\n\nOne.\n\nTwo.\n\nThree.\n\nFour.\n");
    let (app, cx) = open((made, &server.url), 1440., Some(path), cx);
    let ed = writing(&app, cx);
    caret_after(&ed, "Two", cx);
    cx.simulate_input(" mine");
    let theirs = made.committed(path);
    let theirs = theirs.replace("Two.", "Two theirs.");
    made.put(path, &theirs.replace("Four.", "Four theirs."));
    saves(&ed, cx);
    shown(cx, "both");
    (app, ed, cx)
}

/// Puts the caret after the first `words` of the page.
fn caret_after(ed: &Entity<Editor>, words: &str, cx: &mut VisualTestContext) {
    ed.update(cx, |ed, cx| {
        ed.paper.document.clone().update(cx, |d, cx| {
            let at = d.text().find(words).unwrap() + words.len();
            d.go_to(at..at, cx);
        });
    });
}

/// Undoes until the page of `ed` has `words`, or has them no more.
fn undone_until(ed: &Entity<Editor>, words: &str, has: bool, cx: &mut VisualTestContext) {
    let is =
        |cx: &mut VisualTestContext| ed.read_with(cx, |ed, cx| ed.text(cx).contains(words) == has);
    for _ in 0..12 {
        if !is(cx) {
            cx.simulate_keystrokes("ctrl-z");
        }
    }
    assert!(is(cx), "{words}");
}

/// Save both undone, where saving had put a backslash before a bracket that
/// was typed: theirs is still asked about, and stays.
#[gpui::test]
fn save_both_undone_after_a_bracket_keeps_theirs(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, ed, cx) = a_clash_in_the_second_line((&made, &server), cx);
    cx.simulate_keystrokes("escape");
    caret_after(&ed, "One", cx);
    cx.simulate_input(" [[zzz");
    saves(&ed, cx);
    click(cx, "keep-theirs-3");
    click(cx, "conflict-both");
    let done = |cx: &mut VisualTestContext| {
        until(cx, "the save to end", |cx| {
            ed.read_with(cx, |ed, _| !ed.is_saving())
        });
    };
    done(cx);
    let both = made.committed("sea/tides.md");
    assert!(
        both.contains("One [\\[zzz.") && both.contains("Two theirs."),
        "{both}"
    );
    undone_until(&ed, "Two mine.", true, cx);
    turns_to(&app, "sea/kelp.md", cx);
    until_saved(&app, cx);
    assert_eq!(made.committed("sea/tides.md"), both);
    let draft = tides_draft(&made).expect("the words undone to");
    assert!(draft.text.contains("Two mine."));
}

/// Save both undone, and then what was typed too: the brain has the words
/// typed, so taking them out is a change to save. Theirs in the other line
/// stays.
#[gpui::test]
fn undone_past_save_both_the_words_typed_leave_the_brain(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, ed, cx) = a_clash_in_the_second_line((&made, &server), cx);
    click(cx, "keep-mine-1");
    click(cx, "conflict-both");
    until(cx, "the save to end", |cx| {
        ed.read_with(cx, |ed, cx| !ed.is_saving() && !ed.unsaved(cx))
    });
    let both = made.committed("sea/tides.md");
    assert!(
        both.contains("Two mine.") && both.contains("Four theirs."),
        "{both}"
    );
    undone_until(&ed, "Two ", false, cx);
    ed.read_with(cx, |ed, cx| assert!(ed.unsaved(cx)));
    turns_to(&app, "sea/kelp.md", cx);
    until_saved(&app, cx);
    let saved = made.committed("sea/tides.md");
    assert_eq!(saved, both.replace("Two mine.", "Two."));
    assert_eq!(tides_draft(&made), None);
}

/// Somebody else's changes are in every step: undone over two of them and
/// made again, nothing of theirs is lost.
#[gpui::test]
fn undone_and_made_again_over_theirs_nothing_is_lost(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, ed, cx) = a_clash_in_the_second_line((&made, &server), cx);
    click(cx, "keep-mine-1");
    saves(&ed, cx);
    caret_after(&ed, "Three", cx);
    cx.simulate_input(" more");
    let text = made.committed("sea/tides.md");
    made.put(
        "sea/tides.md",
        &text.replace("# Tides", "# The tides\n\nTheirs."),
    );
    saves(&ed, cx);
    let all = made.committed("sea/tides.md");
    for words in ["Theirs.", "Two mine.", "Three more.", "Four theirs."] {
        assert!(all.contains(words), "{words}: {all}");
    }
    undone_until(&ed, "Two ", false, cx);
    ed.read_with(cx, |ed, cx| {
        let text = ed.text(cx);
        assert!(
            text.contains("Theirs.") && text.contains("Four theirs."),
            "{text}"
        );
    });
    cx.simulate_keystrokes("ctrl-y ctrl-y ctrl-y ctrl-y ctrl-y ctrl-y");
    ed.read_with(cx, |ed, cx| {
        assert_eq!(ed.text(cx), all);
        assert!(!ed.unsaved(cx));
    });
    // Without the last words, and with all of theirs.
    undone_until(&ed, "Three ", false, cx);
    turns_to(&app, "sea/kelp.md", cx);
    until_saved(&app, cx);
    let saved = made.committed("sea/tides.md");
    assert_eq!(saved, all.replace("Three more.", "Three."));
}

/// A page that somebody else changed, left: both texts are there when it is
/// opened again, also in another run, and theirs is in the brain.
#[gpui::test]
fn both_texts_come_back_with_a_page_that_was_left(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx1) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let ed = writing(&app, cx1);
    let begun = ed.read_with(cx1, |ed, cx| ed.text(cx).to_owned());
    cx1.simulate_input(" Mine.");
    let theirs = begun.replace("[[kelp]].", "[[kelp]]. Theirs.");
    made.put("sea/tides.md", &theirs);
    turns_to(&app, "sea/kelp.md", cx1);
    until_saved(&app, cx1);
    let draft = tides_draft(&made).expect("the draft");
    assert_eq!(draft.base, begun, "typed in the page before theirs");
    let said = |a: &BrainApp, cx: &App| a.frame.read(cx).status_shown().unwrap().text.clone();
    let words = "Somebody else changed Tides. Your text is kept: open the page to see both.";
    app.read_with(cx1, |a, cx| assert_eq!(said(a, cx), words));
    turns_to(&app, "sea/tides.md", cx1);
    shown(cx1, "both");
    drop((app, ed));

    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    shown(cx, "both");
    let ed = reading_in(&app, cx);
    ed.read_with(cx, |ed, cx| assert!(ed.text(cx).contains("Mine.")));
    assert_eq!(made.committed("sea/tides.md"), theirs);
}

fn tides_draft(made: &Made) -> Option<Draft> {
    draft::read_draft(&made.cache(), "sea/tides.md")
}

/// What is typed while the page is saved is saved after it, when the page
/// is left meanwhile; and a page opened again while it saves is typed in
/// where it was, its steps to undo with it.
#[gpui::test]
fn what_is_typed_while_a_page_is_saved_is_saved_too(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let ed = writing(&app, cx);
    cx.simulate_input(" Saved.");
    // In one go, so that the save cannot end in between.
    let turned = |app: &Entity<BrainApp>, words: &str, back: bool, cx: &mut VisualTestContext| {
        app.update(cx, |a, cx| {
            ed.update(cx, |ed, cx| ed.save(cx));
            put_in(&ed, words, cx);
            let by = |path: &str| a.data.as_ref().unwrap().corpus.by_path(path).unwrap();
            let (kelp, tides) = (by("sea/kelp.md"), by("sea/tides.md"));
            a.open(kelp, cx);
            assert!(ed.read(cx).is_saving());
            let draft = tides_draft(&made).expect("a draft while the save runs");
            assert!(draft.text.contains(words), "{draft:?}");
            if back {
                a.open(tides, cx);
                assert_eq!(a.editing.as_ref(), Some(&ed));
            }
        });
    };
    turned(&app, " Since.", false, cx);
    until_saved(&app, cx);
    let saved = made.committed("sea/tides.md");
    assert!(saved.contains("Saved. Since."), "{saved}");
    assert_eq!(tides_draft(&made), None);

    turns_to(&app, "sea/tides.md", cx);
    let ed = writing(&app, cx);
    cx.simulate_input(" Again.");
    app.update(cx, |a, cx| {
        let by = |path: &str| a.data.as_ref().unwrap().corpus.by_path(path).unwrap();
        let (kelp, tides) = (by("sea/kelp.md"), by("sea/tides.md"));
        a.open(kelp, cx);
        a.open(tides, cx);
        assert_eq!(a.editing.as_ref(), Some(&ed));
    });
    until(cx, "the save to end", |cx| {
        ed.read_with(cx, |ed, cx| !ed.is_saving() && !ed.unsaved(cx))
    });
    cx.simulate_keystrokes("e ctrl-z");
    ed.read_with(cx, |ed, cx| {
        let text = ed.text(cx);
        assert!(
            text.contains("Since.") && !text.contains("Again."),
            "{text}"
        );
    });
}

/// How the words stand is said as it is: kept once the draft is written,
/// saved once the brain has them, and nothing in between.
#[gpui::test]
fn a_page_says_kept_only_once_its_words_are(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let ed = writing(&app, cx);
    let says = |cx: &mut VisualTestContext| ed.read_with(cx, |ed, cx| ed.status(cx).to_string());
    assert_eq!(says(cx), "");
    for words in [" Mine.", " More."] {
        cx.simulate_input(words);
        assert_eq!(
            (says(cx), tides_draft(&made).is_some()),
            (String::new(), words == " More.")
        );
        cx.executor().advance_clock(Duration::from_secs(1));
        until(cx, "the draft", |_| {
            tides_draft(&made).is_some_and(|d| d.text.contains(words))
        });
        cx.run_until_parked();
        assert_eq!(says(cx), "Kept");
    }
    saves(&ed, cx);
    assert_eq!(says(cx), "Saved");
    // Where the draft cannot be written, that is said.
    std::fs::remove_dir_all(made.cache().join("drafts")).unwrap();
    std::fs::write(made.cache().join("drafts"), "").unwrap();
    cx.simulate_input(" End.");
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(says(cx), "Not kept on this computer yet");
}

/// Text that can be neither saved nor kept, as on a full disk, is not said
/// to be kept; it is there when the page is opened again.
#[gpui::test]
fn what_cannot_be_kept_is_said_and_comes_back_while_the_app_is_open(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, ed, cx) = a_clash_in_the_second_line((&made, &server), cx);
    std::fs::remove_dir_all(made.cache().join("drafts")).unwrap();
    std::fs::write(made.cache().join("drafts"), "").unwrap();
    turns_to(&app, "sea/kelp.md", cx);
    cx.run_until_parked();
    let said = app.read_with(cx, |a, cx| {
        a.frame.read(cx).status_shown().unwrap().text.clone()
    });
    assert!(said.contains("could not be kept"), "{said}");
    turns_to(&app, "sea/tides.md", cx);
    assert_eq!(reading_in(&app, cx), ed);
    ed.read_with(cx, |ed, cx| assert!(ed.text(cx).contains("Two mine.")));
    shown(cx, "both");
}

/// A draft written in the background never lands on one written after it.
#[gpui::test]
fn an_older_draft_never_lands_on_a_newer_one(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let ed = writing(&app, cx);
    // In one go, so that the older is still on its way.
    app.update(cx, |_, cx| {
        put_in(&ed, " Older.", cx);
        ed.update(cx, |ed, cx| ed.keep_draft(false, cx));
        put_in(&ed, " Newer.", cx);
        ed.update(cx, |ed, cx| ed.keep_now(cx));
    });
    cx.run_until_parked();
    let draft = tides_draft(&made).expect("the draft");
    assert!(draft.text.contains("Newer."), "{draft:?}");
}

/// What another run of the app keeps while it is open is its own: a page
/// left here as it was does not take it away, and a start does not send it.
/// Once that run has ended, the next start does.
#[gpui::test]
fn what_another_run_types_is_left_to_it(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let begun = made.committed("sea/tides.md");
    let version = ahjo_app_kit::link::server::runtime()
        .block_on(made.at(&[&server.url]).show("sea/tides.md"))
        .unwrap()
        .version;
    let theirs = Draft {
        path: "sea/tides.md".into(),
        text: begun.replace("[[kelp]].", "[[kelp]]. Half a sen"),
        base: begun.clone(),
        version: Some(version),
        goes_by_itself: true,
    };
    let (file, open_there) = draft::kept_by_another(&made.cache(), &theirs);
    let (app, cx1) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let ed = writing(&app, cx1);
    ed.read_with(cx1, |ed, cx| assert_eq!(ed.text(cx), begun));
    turns_to(&app, "sea/kelp.md", cx1);
    // A save of its own, so that one of theirs would have ended.
    writing(&app, cx1);
    cx1.simulate_input(" Mine.");
    turns_to(&app, "sea/tides.md", cx1);
    until_saved(&app, cx1);
    assert_eq!(made.commits("sea/kelp.md"), 2);
    assert_eq!(made.commits("sea/tides.md"), 1);
    assert!(file.exists());
    drop((app, ed, open_there));

    let (app, cx) = open((&made, &server.url), 1440., None, cx);
    until(cx, "what it left in the brain", |_| {
        made.committed("sea/tides.md").contains("Half a sen")
    });
    until_saved(&app, cx);
    assert!(!file.exists());
    assert_eq!(tides_draft(&made), None);
}

/// Somebody else moves the page to another name while it is typed in: the
/// words are kept, said to be, and offered.
#[gpui::test]
fn a_page_renamed_while_it_is_typed_in_loses_no_words(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    writing(&app, cx);
    cx.simulate_input(" Mine.");
    let begun = made.committed("sea/tides.md");
    made.git(&["mv", "sea/tides.md", "sea/currents.md"]);
    made.git(&["commit", "-qm", "Rename the tides"]);
    turns_to(&app, "sea/kelp.md", cx);
    until_saved(&app, cx);
    let said = app.read_with(cx, |a, cx| {
        a.frame.read(cx).status_shown().unwrap().text.clone()
    });
    let words = "Tides was taken out of the brain. Your text is kept: Ctrl+N opens it.";
    assert_eq!(said, words);
    assert_eq!(made.committed("sea/currents.md"), begun);
    assert!(tides_draft(&made).unwrap().text.contains("Mine."));
    until(cx, "the page to be gone here too", |cx| {
        app.update(cx, |a, cx| {
            a.look_again(cx);
            let data = a.data.as_ref().unwrap();
            data.corpus.by_path("sea/tides.md").is_none()
        })
    });
    cx.simulate_keystrokes("ctrl-n");
    let back = noting(&app, cx);
    back.read_with(cx, |e, cx| assert!(e.text(cx).contains("Mine.")));
}

/// A record is not typed in, and says why.
#[gpui::test]
fn a_record_is_not_typed_in(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let kinds = "[kinds.log]\nrecord = true\n";
    made.put("brain.toml", &format!("inbox = \"{INBOX}\"\n{kinds}"));
    made.put(
        "evidence/log.md",
        "---\nkind: log\nsummary: As it came\n---\n# Log\n\nHigh at six.\n",
    );
    let (app, cx) = open((&made, &server.url), 1440., Some("evidence/log.md"), cx);
    let ed = reading_in(&app, cx);
    held_still(cx, "document");
    let document = ed.read_with(cx, |ed, _| ed.paper.document.clone());
    let (at, _) = document.read_with(cx, |d, _| d.where_is("High").unwrap());
    let text = ed.read_with(cx, |ed, cx| ed.text(cx).to_owned());
    cx.simulate_click(at, gpui::Modifiers::none());
    cx.simulate_keystrokes("x backspace enter");
    let says = ed.read_with(cx, |ed, cx| ed.status(cx));
    assert!(says.contains("records stay as received"), "{says}");
    app.read_with(cx, |a, cx| assert!(a.field.read(cx).text.is_empty()));
    // Its Markdown is only read too.
    cx.simulate_keystrokes("ctrl-e");
    cx.simulate_input("x");
    ed.read_with(cx, |ed, cx| assert_eq!(ed.text(cx), text));
}

/// What was typed in a page that is a record now is not sent by itself: it
/// is kept, and said so.
#[gpui::test]
fn what_was_typed_in_a_page_that_is_a_record_now_is_kept(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let kinds = "[kinds.log]\nrecord = true\n";
    made.put("brain.toml", &format!("inbox = \"{INBOX}\"\n{kinds}"));
    let path = "evidence/log.md";
    let text = "---\nkind: log\nsummary: As it came\n---\n# Log\n\nHigh at six.\n";
    made.put(path, text);
    let left = Draft {
        path: path.into(),
        text: text.replace("six.", "six. Mine."),
        base: text.replace("six.", "seven."),
        version: Some("an older one".into()),
        goes_by_itself: true,
    };
    draft::keep_draft(&made.cache(), &left).unwrap();
    let (app, cx) = open((&made, &server.url), 1440., None, cx);
    let said = |a: &BrainApp, cx: &App| Some(a.frame.read(cx).status_shown()?.text.clone());
    until(cx, "that it is a record now", |cx| {
        let said = app.read_with(cx, said);
        said.is_some_and(|said| said.contains("Log is a record now"))
    });
    turns_to(&app, path, cx);
    let ed = reading_in(&app, cx);
    ed.read_with(cx, |ed, cx| {
        assert!(ed.text(cx).contains("Mine."));
    });
    shown(cx, "ask-discard");
    // Nor by putting the two together: it is not offered.
    assert!(cx.debug_bounds("show-both").is_none());
    assert!(cx.debug_bounds("both").is_none());
    turns_to(&app, "sea/kelp.md", cx);
    until_saved(&app, cx);
    assert_eq!(made.committed(path), text);
    let kept = draft::read_draft(&made.cache(), path);
    assert!(kept.unwrap().text.contains("Mine."));
    // It can be discarded, which is asked twice.
    turns_to(&app, path, cx);
    let ed = reading_in(&app, cx);
    click(cx, "ask-discard");
    click(cx, "keep");
    ed.read_with(cx, |ed, cx| assert!(ed.text(cx).contains("Mine.")));
    click(cx, "ask-discard");
    click(cx, "discard");
    gone(cx, "not-saved");
    ed.read_with(cx, |ed, cx| assert_eq!(ed.text(cx), text));
    assert_eq!(draft::read_draft(&made.cache(), path), None);
    app.read_with(cx, |a, cx| assert_eq!(said(a, cx), None));
    assert_eq!(made.committed(path), text);
}

/// A page becomes a record while it is typed in, or it was opened as this
/// computer had it before: from then on it is typed in no more, and what was
/// typed is kept.
#[gpui::test]
fn a_page_that_becomes_a_record_while_it_is_typed_in_is_not_written(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let kinds = "[kinds.log]\nrecord = true\n";
    made.put("brain.toml", &format!("inbox = \"{INBOX}\"\n{kinds}"));
    let path = "sea/log.md";
    let text = "---\nkind: topic\nsummary: As it came\n---\n# Log\n\nHigh at six.\n";
    made.put(path, text);
    let (app, cx) = open((&made, &server.url), 1440., Some(path), cx);
    let ed = writing(&app, cx);
    cx.simulate_input(" Mine.");
    let record = text.replace("topic", "log");
    made.put(path, &record);
    until(cx, "that it is a record now", |cx| {
        app.update(cx, |a, cx| a.look_again(cx));
        ed.read_with(cx, |ed, _| ed.lock() == Some(editor::Lock::Record))
    });
    cx.simulate_input("More.");
    ed.read_with(cx, |ed, cx| {
        assert!(ed.text(cx).ends_with("six. Mine.\n"), "{}", ed.text(cx));
    });
    shown(cx, "ask-discard");
    turns_to(&app, "sea/kelp.md", cx);
    until_saved(&app, cx);
    assert_eq!(made.committed(path), record);
    let kept = draft::read_draft(&made.cache(), path);
    assert!(kept.unwrap().text.contains("Mine."));
}

/// The page's Markdown has its header; what is typed in it is one step in
/// the page.
#[gpui::test]
fn the_header_is_typed_in_in_the_markdown(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let ed = writing(&app, cx);
    cx.simulate_keystrokes("ctrl-e ctrl-home down end");
    cx.simulate_input(", and more");
    cx.simulate_keystrokes("ctrl-e");
    ed.read_with(cx, |ed, cx| {
        assert!(
            ed.text(cx)
                .contains("summary: What we know of Tides, and more\n")
        );
    });
    cx.simulate_keystrokes("ctrl-z");
    ed.read_with(cx, |ed, cx| assert!(!ed.unsaved(cx)));
    cx.simulate_keystrokes("ctrl-y");
    turns_to(&app, "sea/kelp.md", cx);
    until_saved(&app, cx);
    assert!(made.committed("sea/tides.md").contains("Tides, and more\n"));
}

/// `[[` offers pages by name. The one picked is a link by its title, and
/// opens.
#[gpui::test]
fn a_link_is_picked_and_has_its_title(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let ed = writing(&app, cx);
    cx.simulate_input(" And [[res");
    shown(cx, "picks");
    cx.simulate_keystrokes("enter");
    gone(cx, "picks");
    cx.simulate_input(" too.");
    let document = ed.read_with(cx, |ed, _| ed.paper.document.clone());
    ed.read_with(cx, |ed, cx| {
        assert!(
            ed.text(cx).contains("And [[resin]] too."),
            "{}",
            ed.text(cx)
        );
    });
    held_still(cx, "document");
    let (at, _) = document
        .read_with(cx, |d, _| d.where_is("Resin"))
        .expect("the link by its title");
    let on = gpui::point(at.x + px(4.), at.y);
    cx.simulate_click(on, gpui::Modifiers::none());
    until(cx, "the page it leads to", |cx| {
        app.read_with(cx, |a, _| {
            let pages = &a.data.as_ref().unwrap().corpus.pages;
            a.reading.is_some_and(|p| pages[p].path == "wood/resin.md")
        })
    });
}

/// Ctrl+F steps through what it finds in the page.
#[gpui::test]
fn find_steps_through_the_page(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let ed = writing(&app, cx);
    cx.simulate_input(" A tide, a TIDE.");
    cx.simulate_keystrokes("ctrl-f");
    shown(cx, "find");
    cx.simulate_input("tide");
    let mut seen = vec![];
    for _ in 0..4 {
        cx.simulate_keystrokes("enter");
        seen.push(ed.read_with(cx, |ed, cx| {
            let d = ed.paper.document.read(cx);
            d.text()[d.chosen()].to_owned()
        }));
    }
    assert!(
        seen.contains(&"TIDE".into()) && seen.contains(&"tide".into()),
        "{seen:?}"
    );
    cx.simulate_keystrokes("escape");
    gone(cx, "find");
    app.read_with(cx, |a, _| assert!(a.reading.is_some()));
}

/// With its home away a page typed in is kept, said so, and sent when the
/// home is back, without the page being opened.
#[gpui::test]
fn what_is_typed_while_the_brain_is_away_is_sent_when_it_is_back(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    let ed = writing(&app, cx);
    drop(server);
    cx.simulate_input(" Mine.");
    saves(&ed, cx);
    let says = ed.read_with(cx, |ed, cx| ed.status(cx));
    assert_eq!(says, "Kept here until the brain is back");
    turns_to(&app, "sea/kelp.md", cx);
    until_saved(&app, cx);
    assert!(tides_draft(&made).is_some());
    let server = made.serve();
    // Nobody asks it but the app itself, after a while.
    let comes = |words: &str, cx: &mut VisualTestContext| {
        until(cx, "the page in the brain", |cx| {
            cx.executor().advance_clock(ASKS_AGAIN);
            made.committed("sea/tides.md").contains(words)
        });
        until_saved(&app, cx);
        until(cx, "the draft to go", |_| tides_draft(&made).is_none());
    };
    comes("Mine.", cx);
    assert_eq!(made.commits("sea/tides.md"), 2);

    // Also with the page still open.
    turns_to(&app, "sea/tides.md", cx);
    let ed = writing(&app, cx);
    drop(server);
    cx.simulate_input(" More.");
    saves(&ed, cx);
    let _server = made.serve();
    comes("Mine. More.", cx);
    assert_eq!(made.commits("sea/tides.md"), 3);
}

/// What a crash left is sent at the next start: also when the brain has it
/// already, and then nothing is.
#[gpui::test]
fn what_a_crash_left_is_sent_at_the_next_start(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let start = |cx: &mut TestAppContext| {
        let (app, cx) = open((&made, &server.url), 1440., None, cx);
        until(cx, "the draft to go", |_| tides_draft(&made).is_none());
        until_saved(&app, cx);
    };
    let base = made.committed("sea/tides.md");
    let version = ahjo_app_kit::link::server::runtime()
        .block_on(made.at(&[&server.url]).show("sea/tides.md"))
        .unwrap()
        .version;
    let left = Draft {
        path: "sea/tides.md".into(),
        text: base.replace("[[kelp]].", "[[kelp]]. Mine."),
        base,
        version: Some(version),
        goes_by_itself: true,
    };
    draft::keep_draft(&made.cache(), &left).unwrap();
    start(cx);
    assert_eq!(made.committed("sea/tides.md"), left.text);
    assert_eq!(made.commits("sea/tides.md"), 2);
    draft::keep_draft(&made.cache(), &left).unwrap();
    start(cx);
    assert_eq!(made.commits("sea/tides.md"), 2);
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
    // It shows both then, and the first Esc is back to the user's own.
    for keys in ["escape", "escape escape"] {
        cx.simulate_keystrokes(keys);
        until(cx, "the note to be kept", |cx| {
            app.read_with(cx, |a, _| !a.held.is_empty() && a.filing.is_empty())
        });
        assert_eq!(made.committed(&path), theirs);
        cx.simulate_keystrokes("ctrl-n");
        assert_eq!(noting(&app, cx), note);
    }
    // The user's own save puts the two together.
    cx.simulate_keystrokes("ctrl-s");
    click(cx, "keep-mine-1");
    click(cx, "conflict-both");
    until(cx, "mine in the brain", |_| {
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
    app.update(cx, |a, cx| {
        note.update(cx, |e, cx| e.save(cx));
        put_in(&note, " Mostly.", cx);
        a.leave_note(cx);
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
    app.update(cx, |a, cx| a.close(cx));
    until_saved(&app, cx);
    editor.read_with(cx, |e, _| assert!(e.is_gone()));
    cx.simulate_keystrokes("ctrl-n");
    let back = noting(&app, cx);
    back.read_with(cx, |e, cx| assert!(e.text(cx).contains("Mine.")));
    cx.simulate_keystrokes("escape");
    gone(cx, "note-card");
    cx.simulate_keystrokes("ctrl-n");
    assert_eq!(noting(&app, cx), back);
    // It is said first.
    shown(cx, "not-saved");
    assert!(!made.pages().join("sea/tides.md").exists());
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
    let text = other.read_with(cx1, |e, cx| e.text(cx).to_owned());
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
            let text = noting(&app, cx).read_with(cx, |e, cx| e.text(cx).to_owned());
            assert!(text.contains(&format!("Mine {n}.")), "{n}: {text}");
            until(cx, "the one before to be kept again", |cx| {
                app.read_with(cx, |a, _| a.held.len() == 2)
            });
        }
        cx.simulate_keystrokes("ctrl-n");
        let text = noting(&app, cx).read_with(cx, |e, cx| e.text(cx).to_owned());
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

/// What was typed last is saved when the window closes at once, before the
/// app has ended; a note goes on in the next run.
#[gpui::test]
fn closing_the_window_saves_what_was_just_typed(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let (app, cx) = open((&made, &server.url), 1440., Some("sea/tides.md"), cx);
    writing(&app, cx);
    cx.simulate_input(" Last words.");
    cx.simulate_keystrokes("ctrl-n");
    noting(&app, cx);
    cx.simulate_input("Rope.");
    assert!(cx.simulate_close());
    let draft = tides_draft(&made);
    let note = draft::caught_draft(&made.cache(), &[]).expect("the note's draft");
    assert!(note.text.contains("Rope."), "{note:?}");
    app.read_with(cx, |a, _| a.saves.wait(LAST_SAVES));
    let saved = made.committed("sea/tides.md");
    assert!(saved.contains("Last words."), "{saved}, {draft:?}");
    assert_eq!(made.commits("sea/tides.md"), 2);
    assert_eq!(tides_draft(&made), None);
}

/// What was typed in a note that the brain has already is sent at the next
/// start, as with a page.
#[gpui::test]
fn a_note_of_the_brain_typed_in_is_sent_at_the_next_start(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let path = format!("{INBOX}/rope.md");
    made.put(&path, "# Rope\n\nOld.\n");
    let (app, cx1) = open((&made, &server.url), 1440., None, cx);
    app.update_in(cx1, |a, window, cx| {
        a.open_note_at(path.clone(), None, window, cx)
    });
    noting(&app, cx1);
    cx1.simulate_input("Mine.");
    assert!(cx1.simulate_close());
    app.read_with(cx1, |a, _| a.saves.wait(LAST_SAVES));
    drop(app);
    let (app, cx) = open((&made, &server.url), 1440., None, cx);
    until(cx, "the note in the brain", |_| {
        made.committed(&path).contains("Mine.")
    });
    until_saved(&app, cx);
    assert_eq!(draft::read_draft(&made.cache(), &path), None);
}

/// A page has one editor and so one draft, whichever way it is opened: the
/// one it is read in, or a note over the sky until that is closed.
#[gpui::test]
fn a_page_opened_two_ways_has_one_editor(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let path = format!("{INBOX}/rope.md");
    made.put(&path, "# Rope\n\nOld.\n");
    let (app, cx) = open((&made, &server.url), 1440., Some(&path), cx);
    let note_of = |cx: &mut VisualTestContext| {
        app.update_in(cx, |a, window, cx| {
            a.open_note_at(path.clone(), None, window, cx)
        });
    };
    // Whichever comes first.
    note_of(cx);
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
        let both = app.read_with(cx, |a, _| a.editing.is_some() && a.note.is_some());
        assert!(!both, "two editors of one page");
    }
    if app.read_with(cx, |a, _| a.note.is_some()) {
        cx.simulate_keystrokes("escape");
    }
    writing(&app, cx);
    note_of(cx);
    cx.simulate_input(" Mine.");
    app.read_with(cx, |a, cx| {
        assert!(a.note.is_none());
        assert!(
            a.editing
                .as_ref()
                .unwrap()
                .read(cx)
                .text(cx)
                .contains("Mine.")
        );
    });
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
    let ed = reading_in(&app, cx);
    let text = ed.read_with(cx, |ed, cx| ed.text(cx).to_owned());
    cx.simulate_keystrokes("e x");
    ed.read_with(cx, |ed, cx| {
        assert_eq!(ed.text(cx), text);
        assert_eq!(ed.status(cx), "Read only: the brain is away");
    });
    cx.simulate_keystrokes("ctrl-n");
    app.read_with(cx, |a, _| assert!(a.note.is_none(), "it cannot be filed"));

    let _server = made.serve();
    app.update(cx, |a, cx| a.look_again(cx));
    until(cx, "the brain to be back", |cx| {
        app.read_with(cx, |a, _| a.away_from.is_none())
    });
    writing(&app, cx);
    cx.simulate_input(" Mine.");
    ed.read_with(cx, |ed, cx| assert!(ed.text(cx).contains("Mine.")));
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
        note.read_with(cx, |e, cx| e.text(cx).to_owned())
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
            let document = reader.read_with(cx, |r, _| r.paper.document.clone());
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
        let d = r.paper.document.read(cx);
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

/// Redoes until the page of `ed` has `words`.
fn redone_until(ed: &Entity<Editor>, words: &str, cx: &mut VisualTestContext) {
    let is = |cx: &mut VisualTestContext| ed.read_with(cx, |ed, cx| ed.text(cx).contains(words));
    for _ in 0..12 {
        if !is(cx) {
            cx.simulate_keystrokes("ctrl-y");
        }
    }
    assert!(is(cx), "{words}");
}

/// Words saved, undone and saved, and made again are saved again; also where
/// somebody else changed the header alone before the first of the saves.
#[gpui::test]
fn words_made_again_over_a_save_are_saved(cx: &mut TestAppContext) {
    for header in [false, true] {
        let (made, server) = sea_and_wood();
        let path = "sea/tides.md";
        let (_app, ed, cx) = a_clash_in_the_second_line((&made, &server), cx);
        click(cx, "keep-mine-1");
        saves(&ed, cx);
        caret_after(&ed, "Three", cx);
        cx.simulate_input(" more");
        if header {
            let text = made.committed(path);
            made.put(path, &format!("---\nsummary: Theirs\n---\n{text}"));
        }
        saves(&ed, cx);
        assert!(made.committed(path).contains("Three more."));
        undone_until(&ed, "more", false, cx);
        saves(&ed, cx);
        let left = made.committed(path);
        assert!(!left.contains("more"), "{left}");
        redone_until(&ed, "Three more.", cx);
        saves(&ed, cx);
        ed.read_with(cx, |ed, cx| assert!(ed.text(cx).contains("Three more.")));
        let saved = made.committed(path);
        assert_eq!(
            saved,
            left.replace("Three .", "Three more.")
                .replace("Three.", "Three more.")
        );
        assert_eq!(saved.contains("summary: Theirs"), header);
    }
}

/// So they are when they are made again while the undoing is being saved.
#[gpui::test]
fn words_made_again_while_it_saves_are_saved(cx: &mut TestAppContext) {
    let (made, server) = sea_and_wood();
    let path = "sea/tides.md";
    let (_app, ed, cx) = a_clash_in_the_second_line((&made, &server), cx);
    click(cx, "keep-mine-1");
    saves(&ed, cx);
    caret_after(&ed, "Three", cx);
    cx.simulate_input(" more");
    saves(&ed, cx);
    let text = made.committed(path);
    made.put(path, &text.replace("# Tides", "# The tides\n\nTheirs."));
    caret_after(&ed, "One", cx);
    cx.simulate_input(" x");
    saves(&ed, cx);
    undone_until(&ed, "more", false, cx);
    // In one go, so that the save cannot end in between.
    ed.update(cx, |ed, cx| {
        ed.save(cx);
        assert!(ed.is_saving());
        let document = ed.paper.document.clone();
        document.update(cx, |d, cx| (0..6).for_each(|_| d.undo(false, cx)));
        assert!(ed.text(cx).contains("Three more."));
    });
    until(cx, "the save to end", |cx| {
        ed.read_with(cx, |ed, _| !ed.is_saving())
    });
    saves(&ed, cx);
    let saved = made.committed(path);
    assert!(
        saved.contains("Three more.") && saved.contains("Theirs."),
        "{saved}"
    );
}

fn four_lines() -> (Made, Server) {
    let (made, server) = sea_and_wood();
    made.put(TIDES, "# Tides\n\nOne.\n\nTwo.\n\nThree.\n\nFour.\n");
    (made, server)
}

const TIDES: &str = "sea/tides.md";

/// Reads the page again until it has `words` that somebody else wrote.
fn comes_in(app: &Entity<BrainApp>, ed: &Entity<Editor>, words: &str, cx: &mut VisualTestContext) {
    until(cx, "theirs to come in", |cx| {
        app.update(cx, |a, cx| a.look_again(cx));
        ed.read_with(cx, |ed, cx| ed.text(cx).contains(words))
    });
}

/// A draft opened while the brain is away and turned over to its Markdown,
/// which is typed in once the brain is back; theirs, picked there, is what
/// the page becomes and nothing goes over it.
#[gpui::test]
fn theirs_picked_in_a_markdown_opened_while_away_stays(cx: &mut TestAppContext) {
    let (made, server) = four_lines();
    let asks = |made: &Made| {
        ahjo_app_kit::link::server::runtime()
            .block_on(made.at(&[&server.url]).show(TIDES))
            .unwrap()
    };
    let was = asks(&made);
    let (app, cx) = open((&made, &server.url), 1440., None, cx);
    let page = Page {
        may_type: false,
        ..reader::page_of(
            &app.read_with(cx, |a, _| a.data.clone().unwrap()),
            None,
            TIDES,
        )
    };
    let theirs = was.text.replace("Two.", "Two theirs.");
    made.put(TIDES, &theirs);
    let shown = asks(&made);
    // As the app opens a page read from this computer.
    let ed = app.update(cx, |a, cx| {
        let paper = Paper::new(cx);
        (paper.document).update(cx, |d, cx| d.open(was.text.clone(), page.clone(), cx));
        let draft = Draft {
            path: TIDES.into(),
            text: was.text.replace("Two.", "Two mine."),
            base: was.text.clone(),
            version: Some(was.version.clone()),
            goes_by_itself: true,
        };
        let opened = editor::Opened {
            path: TIDES.into(),
            title: "Tides".into(),
            version: Some(was.version.clone()),
            draft: Some(draft),
            fresh: None,
            lock: Some(Lock::Away),
        };
        let (data, reader) = (a.data.clone().unwrap(), Some(a.reader.clone()));
        a.editor(&data, opened, paper, page.clone(), reader, cx)
    });
    app.update_in(cx, |_, window, cx| {
        ed.update(cx, |ed, cx| {
            ed.turn_over(window, cx);
            ed.reread(&shown, false, false, page.clone(), cx);
            assert!(ed.is_both() && ed.is_over());
            ed.picked(|| Side::Theirs);
            ed.save(cx);
        });
    });
    until(cx, "the save to end", |cx| {
        ed.read_with(cx, |ed, _| !ed.is_saving())
    });
    assert_eq!(made.committed(TIDES), theirs);
    ed.update(cx, |ed, cx| {
        assert_eq!(ed.text(cx), theirs);
        let code = ed.code.clone().unwrap();
        code.update(cx, |c, cx| c.replace_all(&[0..0], "Typed.\n", cx));
        assert!(ed.text(cx).starts_with("Typed.\n"), "it is typed in again");
    });
}

/// Places far apart that were changed in the Markdown are apart to undo
/// too: what somebody else wrote between them goes in, and a word that was
/// never saved comes back.
#[gpui::test]
fn a_word_taken_out_in_the_markdown_comes_back_over_theirs(cx: &mut TestAppContext) {
    let (made, server) = four_lines();
    let (app, cx) = open((&made, &server.url), 1440., Some(TIDES), cx);
    let ed = writing(&app, cx);
    caret_after(&ed, "One", cx);
    cx.simulate_input(" precious");
    cx.simulate_keystrokes("ctrl-e");
    ed.update(cx, |ed, cx| {
        ed.code.clone().unwrap().update(cx, |c, cx| {
            let text = c.text().replace("One precious", "One");
            let text = text.replace("Four.", "Four more.");
            c.replace_all(&[0..c.text().len()], &text, cx);
        })
    });
    cx.simulate_keystrokes("ctrl-e");
    let text = made.committed(TIDES);
    made.put(TIDES, &text.replace("Two.", "Two theirs."));
    saves(&ed, cx);
    undone_until(&ed, "One precious", true, cx);
    let text = ed.read_with(cx, |ed, cx| ed.text(cx).to_owned());
    assert!(text.contains("Two theirs."), "{text}");
    assert!(bounds(cx, "undo-anew").is_none());
}

/// Where somebody else changed the words that undo or redo would bring
/// back, the page says so, until that was seen.
#[gpui::test]
fn undo_that_starts_anew_is_said_once(cx: &mut TestAppContext) {
    let (made, server) = four_lines();
    let (app, cx) = open((&made, &server.url), 1440., Some(TIDES), cx);
    let ed = writing(&app, cx);
    caret_after(&ed, "Two", cx);
    cx.simulate_input(" words of mine");
    undone_until(&ed, "Two ", false, cx);
    let text = made.committed(TIDES);
    made.put(TIDES, &text.replace("Two.", "Quite another of theirs"));
    comes_in(&app, &ed, "theirs", cx);
    shown(cx, "undo-anew");
    click(cx, "undo-seen");
    gone(cx, "undo-anew");
    cx.simulate_keystrokes("ctrl-y");
    let text = ed.read_with(cx, |ed, cx| ed.text(cx).to_owned());
    assert_eq!(text, made.committed(TIDES));
}

/// The brain has words already whose save got no answer: made again here,
/// they are there once.
#[gpui::test]
fn words_the_brain_has_already_are_not_made_again_twice(cx: &mut TestAppContext) {
    let (made, server) = four_lines();
    let (app, cx) = open((&made, &server.url), 1440., Some(TIDES), cx);
    let ed = writing(&app, cx);
    caret_after(&ed, "Two", cx);
    cx.simulate_input(" mine");
    undone_until(&ed, "Two ", false, cx);
    let text = made.committed(TIDES).replace("Two.", "Two mine.");
    made.put(TIDES, &text);
    comes_in(&app, &ed, "Two mine", cx);
    for _ in 0..3 {
        cx.simulate_keystrokes("ctrl-y");
        assert_eq!(ed.read_with(cx, |ed, cx| ed.text(cx).to_owned()), text);
    }
}
