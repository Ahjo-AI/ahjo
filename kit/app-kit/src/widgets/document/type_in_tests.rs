//! Typing in a document on a page: its keys, its caret and what it tells.

use super::view::{Document, DocumentEvent, Page};
use gpui::{
    ClipboardItem, Entity, EntityInputHandler, Focusable, Modifiers, MouseButton, Pixels, Point,
    Render, ScrollHandle, TestAppContext, VisualTestContext, Window, div, point, prelude::*, px,
    size,
};

struct Sheet {
    document: Entity<Document>,
    scroll: ScrollHandle,
    told: Vec<DocumentEvent>,
}

impl Render for Sheet {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        crate::widgets::pane::scroll("sheet")
            .size_full()
            .track_scroll(&self.scroll)
            .child(div().flex_none().w(px(300.)).child(self.document.clone()))
    }
}

struct Typist<'a> {
    sheet: Entity<Sheet>,
    d: Entity<Document>,
    cx: &'a mut VisualTestContext,
}

fn typist<'a>(text: &str, may_type: bool, cx: &'a mut TestAppContext) -> Typist<'a> {
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::default());
        crate::widgets::field::bind_keys(cx);
    });
    let (sheet, cx) = cx.add_window_view(|_, cx| {
        let scroll = ScrollHandle::new();
        let document = cx.new(|cx| Document::new(cx).in_scroll(&scroll));
        cx.subscribe(&document, |me: &mut Sheet, _, e: &DocumentEvent, _| {
            me.told.push(e.clone())
        })
        .detach();
        let page = Page {
            may_type,
            ..Page::default()
        };
        document.update(cx, |d, cx| d.open(text.into(), page, cx));
        Sheet {
            document,
            scroll,
            told: vec![],
        }
    });
    cx.simulate_resize(size(px(400.), px(300.)));
    let d = sheet.read_with(cx, |s, _| s.document.clone());
    cx.update(|window, cx| window.focus(&d.focus_handle(cx), cx));
    cx.run_until_parked();
    Typist { sheet, d, cx }
}

impl Typist<'_> {
    /// The text with `|` where the caret is, or the choice between two.
    fn shown(&self) -> String {
        self.d.read_with(self.cx, |d, _| {
            let mut text = d.text().to_string();
            let chosen = d.typing.selected.clone();
            text.insert(chosen.end, '|');
            if !chosen.is_empty() {
                text.insert(chosen.start, '|');
            }
            text
        })
    }

    fn keys(&mut self, keys: &str) -> String {
        self.cx.simulate_keystrokes(keys);
        self.settle();
        self.shown()
    }

    fn types(&mut self, words: &str) -> String {
        self.cx.simulate_input(words);
        self.settle();
        self.shown()
    }

    fn settle(&mut self) {
        for _ in 0..3000 {
            self.cx.run_until_parked();
            let asked = (self.cx).update(|window, cx| window.simulate_next_frame(cx));
            if asked == 0 {
                return;
            }
        }
        panic!("the document asks for frames without end");
    }

    fn click(&mut self, at: Point<Pixels>) {
        let none = Modifiers::none();
        self.cx.simulate_mouse_down(at, MouseButton::Left, none);
        self.cx.simulate_mouse_up(at, MouseButton::Left, none);
        self.settle();
    }

    fn told(&mut self) -> Vec<DocumentEvent> {
        (self.sheet).update(self.cx, |s, _| std::mem::take(&mut s.told))
    }

    /// The caret is drawn, and inside the window.
    #[track_caller]
    fn caret(&self) -> gpui::Bounds<Pixels> {
        let caret = self.d.read_with(self.cx, |d, _| d.caret());
        let caret = caret.expect("the caret's text is in view");
        assert!(
            caret.top() >= px(0.) && caret.bottom() <= px(300.),
            "{caret:?}"
        );
        caret
    }
}

#[gpui::test]
fn keys_write_and_undo_takes_back(cx: &mut TestAppContext) {
    let mut t = typist("", true, cx);
    assert_eq!(t.types("# Tides"), "# Tides|");
    assert_eq!(t.keys("enter"), "# Tides\n\n|");
    assert_eq!(t.types("so *big*"), "# Tides\n\nso *big|*");
    assert_eq!(t.keys("ctrl-z"), "# Tides\n\nso *big\\*|");
    assert_eq!(t.keys("ctrl-y"), "# Tides\n\nso *big|*");
    // Typed marks end where they close: what follows is plain again.
    t.keys("ctrl-z backspace");
    t.types("*");
    t.types(" ");
    assert_eq!(t.keys("ctrl-b"), "# Tides\n\nso *big* |");
    assert_eq!(t.types("one two"), "# Tides\n\nso *big* **one two|**");
    assert_eq!(t.keys("ctrl-1"), "# Tides\n\n# so *big* **one two|**");
    assert_eq!(t.keys("ctrl-backspace"), "# Tides\n\n# so *big* **one** |");
    t.keys("ctrl-1 enter");
    t.types("- a");
    t.keys("enter tab");
    assert_eq!(t.types("b"), "# Tides\n\nso *big* **one** \n\n- a\n  - b|");
    assert_eq!(
        t.keys("shift-tab"),
        "# Tides\n\nso *big* **one** \n\n- a\n- b|"
    );
    let told = t.told();
    assert!(
        told.iter().all(|e| *e == DocumentEvent::Changed),
        "{told:?}"
    );
    while t.d.read_with(t.cx, |d, _| d.typing.can_undo()) {
        t.keys("ctrl-z");
    }
    assert_eq!(t.shown(), "|");
}

#[gpui::test]
fn the_caret_goes_from_letter_to_letter_as_they_are_drawn(cx: &mut TestAppContext) {
    let mut t = typist("a **b** c\n\n---\n\n- d\\*", true, cx);
    assert_eq!(t.shown(), "|a **b** c\n\n---\n\n- d\\*");
    assert_eq!(t.keys("right right right"), "a **b|** c\n\n---\n\n- d\\*");
    assert_eq!(t.keys("right right right"), "a **b** c\n\n---\n\n- |d\\*");
    assert_eq!(t.keys("right right"), "a **b** c\n\n---\n\n- d\\*|");
    assert_eq!(t.keys("ctrl-left left left"), "a **b** c|\n\n---\n\n- d\\*");
    assert_eq!(
        t.keys("shift-left shift-left"),
        "a **b|** c|\n\n---\n\n- d\\*"
    );
    assert_eq!(t.keys("left"), "a **b|** c\n\n---\n\n- d\\*");
    t.keys("ctrl-a");
    assert_eq!(t.keys("backspace"), "|");
}

/// The app around it has a use of its own for the same key.
#[gpui::test]
fn the_documents_keys_come_before_the_apps(cx: &mut TestAppContext) {
    gpui::actions!(sheet, [Other]);
    let mut t = typist("One", true, cx);
    t.cx.update(|_, cx| {
        cx.bind_keys([
            gpui::KeyBinding::new("ctrl-b", Other, None),
            gpui::KeyBinding::new("ctrl-1", Other, None),
        ]);
    });
    assert_eq!(t.keys("ctrl-a ctrl-b"), "**|One|**");
    assert_eq!(t.keys("ctrl-1"), "# **|One|**");
}

/// Up, Down, Home and End go by the lines as they are wrapped, and keep to
/// where across the page they began.
#[gpui::test]
fn the_caret_goes_by_lines(cx: &mut TestAppContext) {
    let long = "ill ".repeat(60);
    let text = format!("{}\n\nab\n\n{}", long.trim(), long.trim());
    let mut t = typist(&text, true, cx);
    let at = |t: &Typist| t.d.read_with(t.cx, |d, _| d.typing.cursor());
    t.keys("end");
    let (end, first) = (at(&t), t.caret());
    assert!(end > 10 && end < text.len() / 2, "{end}");
    assert!(first.left() > px(200.), "it stands at the end of its line");
    // The same place is the next line's start.
    t.keys("right left");
    assert_eq!(at(&t), end);
    assert!(t.caret().top() > first.top());
    t.keys("home");
    assert_eq!(at(&t), end);
    t.keys("up end");
    assert_eq!((at(&t), t.caret()), (end, first));
    // Down through a short line and back out as far across.
    t.keys("ctrl-home right right right right right right right");
    let across = t.caret().left();
    for _ in 0..20 {
        t.keys("down");
        if at(&t) > text.find("ab").expect("ab") + 4 {
            break;
        }
    }
    assert!((t.caret().left() - across).abs() < px(3.), "{across:?}");
    t.keys("shift-end");
    assert!(t.d.read_with(t.cx, |d, _| d.selection()).is_some());
    t.keys("down down down down down down down down down");
    assert_eq!(at(&t), text.len());
}

#[gpui::test]
fn the_page_goes_to_the_caret(cx: &mut TestAppContext) {
    let part =
        |n| format!("## Part {n}\n\nWords of part {n}, and then some more.\n\n- one\n- two\n");
    let text = (0..100).map(part).collect::<Vec<_>>().join("\n");
    let mut t = typist(&text, true, cx);
    t.caret();
    t.keys("ctrl-end");
    t.caret();
    t.types("x");
    t.caret();
    assert!(t.d.read_with(t.cx, |d, _| d.text().ends_with("- twox\n")));
    t.keys("ctrl-home");
    t.caret();
    // One line at a time, into blocks that were not built.
    let mut last = 0;
    for _ in 0..40 {
        t.keys("down");
        t.caret();
        let at = t.d.read_with(t.cx, |d, _| d.typing.cursor());
        assert!(at > last);
        last = at;
    }
    // Typing brings back a caret scrolled away from.
    t.sheet.update(t.cx, |s, cx| {
        s.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    });
    t.settle();
    assert!(t.d.read_with(t.cx, |d, _| d.caret()).is_none());
    t.types("y");
    t.caret();
    for _ in 0..12 {
        t.keys("enter");
        t.types("z");
        t.caret();
    }
}

#[gpui::test]
fn what_is_composed_is_one_step(cx: &mut TestAppContext) {
    let mut t = typist("a ", true, cx);
    t.keys("ctrl-end");
    let compose = |t: &mut Typist, text: &str, done: bool| {
        (t.cx).update(|window, cx| {
            t.d.update(cx, |d, cx| match done {
                true => d.replace_text_in_range(None, text, window, cx),
                false => d.replace_and_mark_text_in_range(None, text, None, window, cx),
            })
        });
        t.settle();
    };
    compose(&mut t, "ni", false);
    compose(&mut t, "你*", false);
    let marked = t.d.read_with(t.cx, |d, _| d.typing.marked.clone());
    assert_eq!(marked, Some(2..6));
    assert_eq!(t.told(), []);
    compose(&mut t, "你好", true);
    assert_eq!(t.shown(), "a 你好|");
    assert_eq!(t.told(), [DocumentEvent::Changed]);
    assert_eq!(t.keys("ctrl-z"), "a |");

    // Done as it was last composed, the page is told all the same.
    t.told();
    compose(&mut t, "好", false);
    compose(&mut t, "好", true);
    assert_eq!(t.told(), [DocumentEvent::Changed]);
    t.keys("ctrl-z");

    // One given up leaves nothing.
    compose(&mut t, "ni", false);
    compose(&mut t, "", false);
    assert_eq!(t.shown(), "a |");
    assert_eq!(t.d.read_with(t.cx, |d, _| d.typing.marked.clone()), None);
}

#[gpui::test]
fn words_are_cut_and_pasted_as_markdown(cx: &mut TestAppContext) {
    let mut t = typist("One **two** three", true, cx);
    t.keys("ctrl-right right");
    assert_eq!(t.keys("ctrl-shift-right ctrl-x"), "One | three");
    let kept = t.cx.update(|_, cx| cx.read_from_clipboard());
    assert_eq!(kept.and_then(|c| c.text()).as_deref(), Some("**two**"));
    assert_eq!(t.keys("ctrl-end ctrl-v"), "One  three**two|**");
    let list = ClipboardItem::new_string("- a\n- b".into());
    t.cx.update(|_, cx| cx.write_to_clipboard(list));
    assert_eq!(t.keys("ctrl-a ctrl-v"), "- a\n- b|");
}

#[gpui::test]
fn a_blank_line_is_drawn_only_while_the_caret_is_on_it(cx: &mut TestAppContext) {
    let mut t = typist("One\n\nTwo", true, cx);
    t.keys("end enter");
    let count = |t: &Typist| t.d.read_with(t.cx, |d, _| d.blocks().len());
    assert_eq!((t.shown().as_str(), count(&t)), ("One\n\n|\n\nTwo", 3));
    let line = t.caret();
    let two = t.d.read_with(t.cx, |d, _| d.where_is("Two")).expect("Two");
    assert!(line.bottom() <= two.0.y);
    t.click(two.1 - point(px(1.), px(0.)));
    assert_eq!((t.shown().as_str(), count(&t)), ("One\n\n\n\nTwo|", 2));
}

#[gpui::test]
fn a_click_ticks_a_box(cx: &mut TestAppContext) {
    let mut t = typist("- [ ] look\n- go", true, cx);
    let (at, _) = t.d.read_with(t.cx, |d, _| d.where_is("look")).expect("it");
    t.click(at - point(px(12.), px(0.)));
    assert_eq!(t.shown(), "- [x] |look\n- go");
    let (at, _) = t.d.read_with(t.cx, |d, _| d.where_is("go")).expect("it");
    t.click(at - point(px(12.), px(0.)));
    assert_eq!(t.shown(), "- [x] look\n- |go");
}

#[gpui::test]
fn tab_outside_a_list_leaves_the_document(cx: &mut TestAppContext) {
    let mut t = typist("One\n\n- a", true, cx);
    t.keys("tab shift-tab");
    let leaves = |back| DocumentEvent::Leaves { back };
    assert_eq!(t.told(), [leaves(false), leaves(true)]);
    t.keys("ctrl-end tab");
    assert_eq!(t.told(), []);
}

#[gpui::test]
fn keys_go_from_cell_to_cell(cx: &mut TestAppContext) {
    let table = "| a | b |\n|---|---|\n| c | d |";
    let mut t = typist(table, true, cx);
    let at = |t: &Typist| t.d.read_with(t.cx, |d, _| d.typing.cursor());
    let place = |words: &str| table.find(words).expect("a cell") + 1;
    t.keys("tab");
    assert_eq!(at(&t), place("b"));
    t.keys("enter");
    assert_eq!(at(&t), place("d"));
    t.keys("shift-tab");
    assert_eq!(at(&t), place("c"));
    // A space typed is there for the next word, and not kept by leaving.
    t.types(" e");
    assert!(t.d.read_with(t.cx, |d, _| d.text().contains("| c e |")));
    t.keys("backspace backspace up");
    assert_eq!(at(&t), place("a"));
    t.keys("down down");
    let text = t.d.read_with(t.cx, |d, _| d.text().to_string());
    assert_eq!((text, at(&t)), (format!("{table}\n\n"), table.len() + 2));
    let told = t.told();
    assert!(
        !told
            .iter()
            .any(|e| matches!(e, DocumentEvent::Leaves { .. }))
    );
    t.keys("ctrl-home shift-tab");
    assert_eq!(t.told(), []);
    // The cell left behind is drawn without the space.
    t.keys("end");
    t.types(" ");
    t.keys("right");
    t.d.read_with(t.cx, |d, _| {
        let read = d.page.read(d.text(), d.typing.cursor());
        assert!(d.blocks == read, "drawn as if the caret were there");
    });
}

/// Every place in code is reached, a tab in one step, and Down leaves it at
/// the document's end alone.
#[gpui::test]
fn the_caret_goes_through_code_and_out(cx: &mut TestAppContext) {
    let mut t = typist("```\n\ta\nb\n```\n\nc\n\n```\nd\n```", true, cx);
    assert_eq!(t.shown(), "```\n|\ta\nb\n```\n\nc\n\n```\nd\n```");
    t.keys("right");
    assert!(t.shown().contains("\t|a"));
    t.keys("left");
    assert!(t.shown().contains("|\ta"));
    t.keys("down down");
    // As far across as it was, which may be past a letter.
    let is_at = |t: &Typist, word: &str| {
        t.shown().contains(&format!("|{word}")) || t.shown().contains(&format!("{word}|"))
    };
    assert!(is_at(&t, "c"), "{}", t.shown());
    t.keys("down");
    assert!(is_at(&t, "d"), "{}", t.shown());
    assert_eq!(t.told(), []);
    t.keys("down");
    assert!(t.shown().ends_with("```\nd\n```\n\n|"), "{}", t.shown());
    t.caret();
    assert_eq!(t.told(), [DocumentEvent::Changed]);
    // There is a place now: no more is written.
    t.keys("up down");
    assert!(t.shown().ends_with("```\nd\n```\n\n|"), "{}", t.shown());
    assert_eq!(t.told(), []);
    t.keys("up ctrl-a down");
    assert_eq!(t.told(), []);
}

#[gpui::test]
fn a_unit_is_chosen_before_it_goes(cx: &mut TestAppContext) {
    let text = "a\n\n---\n\nb";
    let mut t = typist(text, true, cx);
    assert_eq!(t.keys("end delete"), "a\n\n|---|\n\nb");
    assert_eq!(t.told(), []);
    // The arrows go on from it as if it were not there.
    assert_eq!(t.keys("right"), "a\n\n---\n\n|b");
    assert_eq!(t.keys("backspace left"), "a|\n\n---\n\nb");
    assert_eq!(t.keys("delete down"), "a\n\n---\n\n|b");
    assert_eq!(t.keys("backspace up"), "|a\n\n---\n\nb");
    t.keys("end delete ctrl-c");
    let kept = t.cx.update(|_, cx| cx.read_from_clipboard());
    assert_eq!(kept.and_then(|c| c.text()).as_deref(), Some("---"));
    assert_eq!(t.keys("delete"), "a|\n\nb");
    assert_eq!(t.told(), [DocumentEvent::Changed]);
    assert_eq!(t.keys("ctrl-z"), "a\n\n|---|\n\nb");
    // To choose it is no step to undo.
    let mut t = typist(text, true, t.cx);
    t.types("x");
    t.keys("end delete");
    assert_eq!(t.keys("ctrl-z"), "|a\n\n---\n\nb");
}

/// A document that begins and ends with rules has its caret in words, and
/// all of it is chosen with them.
#[gpui::test]
fn the_caret_stands_in_words_beside_rules(cx: &mut TestAppContext) {
    let mut t = typist("---\n\na\n\n---", true, cx);
    assert_eq!(t.shown(), "---\n\n|a\n\n---");
    assert_eq!(t.keys("ctrl-end"), "---\n\na|\n\n---");
    assert_eq!(t.keys("ctrl-a"), "|---\n\na\n\n---|");
    assert_eq!(t.keys("backspace"), "|");
    // With nothing but a rule, what is typed comes after it.
    let mut t = typist("---", true, t.cx);
    assert_eq!(t.types("x"), "---\n\nx|");
}

/// Nothing a reader presses changes a page that is only read.
#[gpui::test]
fn a_document_only_read_takes_no_keys(cx: &mut TestAppContext) {
    let mut t = typist("- [ ] One\n\nTwo", false, cx);
    let (at, _) = t.d.read_with(t.cx, |d, _| d.where_is("One")).expect("it");
    t.click(at - point(px(12.), px(0.)));
    // Where each key would change something, were it typed in.
    t.keys("ctrl-c");
    let (_, end) = t.d.read_with(t.cx, |d, _| d.where_is("Two")).expect("it");
    t.click(end - point(px(1.), px(0.)));
    t.types("x");
    t.keys("enter backspace delete tab ctrl-v ctrl-b ctrl-1 ctrl-z ctrl-x");
    assert_eq!(
        t.d.read_with(t.cx, |d, _| d.text().to_string()),
        "- [ ] One\n\nTwo"
    );
    assert_eq!(t.told(), []);
}

/// A page of which nothing is shown has a line to type on, and what is
/// typed there is no part of what is hidden.
#[gpui::test]
fn a_page_all_hidden_has_a_place_to_type(cx: &mut TestAppContext) {
    for head in ["---\nkind: a\n---", "---\nkind: a\n---\n"] {
        let mut t = typist("", true, cx);
        let page = Page {
            may_type: true,
            hides: Some(std::rc::Rc::new(move |_| {
                std::iter::once(0..head.len()).collect()
            })),
            ..Page::default()
        };
        t.d.update(t.cx, |d, cx| d.open(head.into(), page, cx));
        t.settle();
        t.caret();
        let head = head.trim_end();
        // A key that changes nothing leaves every byte.
        t.keys("backspace");
        let left = t.keys("space");
        assert_eq!(left.replace('|', "").trim_end(), head);
        assert_eq!(t.types("Words"), format!("{head}\nWords|"));
        t.keys("ctrl-a");
        assert_eq!(t.keys("backspace"), format!("{head}\n|"));
        assert_eq!(t.types("New"), format!("{head}\nNew|"));
        t.caret();
    }
}

/// What the page puts in place of what was typed is one step to undo, and
/// what it keeps out of sight is none.
#[gpui::test]
fn the_page_changes_the_text_as_a_step_or_beside_them(cx: &mut TestAppContext) {
    let mut t = typist("day: 1\n\nSee ", true, cx);
    t.keys("ctrl-end");
    t.types("[[ti");
    let (words, at) = (t.d).read_with(t.cx, |d, _| {
        let (words, at) = d.at_caret().unwrap();
        (words.to_string(), at)
    });
    assert_eq!((&*words, at), ("See [[ti", 8));
    t.told();
    t.d.update(t.cx, |d, cx| d.put(4..8, "[[tides]]", cx));
    assert_eq!(t.shown(), "day: 1\n\nSee [[tides]]|");
    assert_eq!(t.told(), [DocumentEvent::Changed]);
    t.d.update(t.cx, |d, cx| {
        let text = d.text().replace("day: 1", "day: 22");
        d.amend(&text, cx)
    });
    assert_eq!(t.shown(), "day: 22\n\nSee [[tides]]|");
    assert_eq!(t.told(), []);
    let undone = t.keys("ctrl-z");
    assert!(undone.ends_with("ti|"), "{undone}");
    assert!(t.keys("ctrl-y").ends_with("See [[tides]]|"));
}

/// What somebody else wrote comes in around the caret, and undoing goes on
/// with what was typed here.
#[gpui::test]
fn somebody_elses_words_come_in_beside_the_steps(cx: &mut TestAppContext) {
    let mut t = typist("One.\n\nTwo.\n\nThree.\n", true, cx);
    t.keys("ctrl-home down end");
    t.types(" Mine.");
    t.told();
    (t.d).update(t.cx, |d, cx| {
        d.join("Zero.\n\nOne.\n\nTwo. Mine.\n\nThree. Theirs.\n", cx)
    });
    let shown = "Zero.\n\nOne.\n\nTwo. Mine.|\n\nThree. Theirs.\n";
    assert_eq!(t.shown(), shown);
    assert_eq!(t.told(), []);
    let undone = t.keys("ctrl-z ctrl-z");
    assert_eq!(undone, shown.replace(" Mine.", ""));
    assert_eq!(t.keys("ctrl-shift-z ctrl-shift-z"), shown);

    // Also where the same place was typed in here, and that undone by hand.
    t.keys("ctrl-end left left left");
    t.types("x y");
    t.keys("backspace backspace backspace");
    let trio = "Zero.\n\nOne.\n\nTwo. Mine.\n\nTrio\n";
    (t.d).update(t.cx, |d, cx| d.join(trio, cx));
    let undone = t.keys("ctrl-z ctrl-z ctrl-z ctrl-z");
    assert!(
        undone.contains("Trio") && !undone.contains("Theirs."),
        "{undone}"
    );
}

/// The line typed in stays where it is on the screen as lines come in over
/// it; one out of view is not gone to.
#[gpui::test]
fn the_caret_stands_still_as_somebody_elses_lines_come_in(cx: &mut TestAppContext) {
    let text = "Line.\n\n".repeat(40);
    let mut t = typist(&text, true, cx);
    t.keys("ctrl-end");
    let caret = |t: &Typist| t.d.read_with(t.cx, |d, _| d.caret());
    let was = caret(&t).unwrap();
    let theirs = format!("{}{text}", "Theirs.\n\n".repeat(3));
    let theirs = format!(
        "{}Near.\n\nLine.\n\n",
        theirs.strip_suffix("Line.\n\n").unwrap()
    );
    t.d.update(t.cx, |d, cx| d.join(&theirs, cx));
    t.settle();
    assert_eq!(caret(&t).unwrap().origin, was.origin);

    (t.sheet).read_with(t.cx, |s, _| s.scroll.set_offset(point(px(0.), px(0.))));
    t.cx.update(|window, _| window.refresh());
    t.settle();
    assert_eq!(caret(&t), None);
    (t.d).update(t.cx, |d, cx| d.join(&theirs.replace("Near.", "Far."), cx));
    t.settle();
    assert_eq!(caret(&t), None);
}

/// Brackets that open no link are told of, and those of a link or of code
/// are not.
#[gpui::test]
fn brackets_that_open_no_link_are_found(cx: &mut TestAppContext) {
    let text = "a [[b\n\n[[oak]] `[[c` [\\[d\n\n```\n[[e\n```\n\n- [[[f\n";
    let t = typist(text, true, cx);
    let found = t.d.read_with(t.cx, |d, _| d.open_brackets());
    let first = text.find("[[b").unwrap() + 1;
    let last = text.find("[[[f").unwrap();
    assert_eq!(found, [first, last + 1, last + 2]);
}

/// Find looks in the words as they are drawn, over marks they do not show,
/// and a place gone to is chosen and in view.
#[gpui::test]
fn find_reads_what_is_drawn(cx: &mut TestAppContext) {
    let text = format!("A so**me**thing.\n\n{}Something", "Line.\n\n".repeat(60));
    let mut t = typist(&text, true, cx);
    let found = (t.d).update(t.cx, |d, cx| d.find("something", cx).to_vec());
    let drawn: Vec<&str> = found.iter().map(|r| &text[r.clone()]).collect();
    assert_eq!(drawn, ["so**me**thing", "Something"]);
    t.d.update(t.cx, |d, cx| d.go_to(found[1].clone(), cx));
    t.settle();
    let seen = t.d.read_with(t.cx, |d, _| d.where_is("Something"));
    assert!(seen.is_some_and(|(at, _)| at.y < px(300.)), "{seen:?}");
    assert!(t.d.update(t.cx, |d, cx| d.find("", cx).is_empty()));
}
