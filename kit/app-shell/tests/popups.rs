//! A popup behaves the same way on every page, because the shell does it
//! all but its content: it opens beside what was clicked and stays on the
//! screen, Escape closes only the top one, a press outside closes it or
//! not as it declares and never reaches the page under it, and when it
//! closes the keyboard goes back where it was: to a terminal, which then
//! gets its keys again. A layer's close control, which the shell draws as
//! it draws a popup's, closes that layer alone in the same way. A toy page,
//! made here, with a stand-in terminal.

use ahjo_app_kit::frame::{Cover, Layer, Status};
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::popup::{self, OpensPopup, OpensPopupOnClick, Outside, Popup, PopupId, Spot};
use ahjo_app_kit::theme::theme;
use ahjo_app_kit::widgets::pane;
use ahjo_app_kit::{Build, Host, Mounted, Page, mount};
use ahjo_app_shell::Shell;
use gpui::{
    App, Bounds, Entity, FocusHandle, KeyDownEvent, Modifiers, MouseButton, Pixels, TestAppContext,
    VisualTestContext, Window, div, point, prelude::*, px, size,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// A small form in a popup: its own field, counting the keys it gets.
struct Form {
    name: &'static str,
    focus: FocusHandle,
    keys: Rc<Cell<usize>>,
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let name = self.name;
        let keys = self.keys.clone();
        div()
            .debug_selector(move || name.into())
            .track_focus(&self.focus)
            .on_key_down(move |_: &KeyDownEvent, _, _| keys.set(keys.get() + 1))
            .w(px(320.))
            .h(px(200.))
            .child(
                div()
                    .id("inner-open")
                    .debug_selector(|| "inner-open".into())
                    .size(px(40.))
                    .on_popup_click(|spot, _, cx| {
                        PAD.with(|p| p.borrow().clone())
                            .expect("Pad")
                            .update(cx, |p, cx| p.open_at(spot, "inner", Outside::Close, cx));
                    }),
            )
    }
}

/// The page: a terminal stand-in filling it, and buttons in two corners
/// that open a popup.
struct Pad {
    host: Host,
    term: FocusHandle,
    term_keys: usize,
    presses: usize,
    forms: Vec<(PopupId, Entity<Form>)>,
    /// What a popup asks before Escape or a press outside closes it.
    may_close: Rc<Cell<bool>>,
    /// Unsaved work that holds the window open.
    dirty: Option<String>,
    /// The rows of its menu button that ran.
    ran: Vec<&'static str>,
    /// What the popup the page draws itself holds the keyboard with.
    held: FocusHandle,
    /// The page no longer draws that popup's content.
    gone: bool,
}

thread_local! {
    static PAD: RefCell<Option<Entity<Pad>>> = const { RefCell::new(None) };
}

impl Page for Pad {
    const ID: &'static str = "pad";
    const TITLE: &'static str = "Pad";
    fn focus(&self, _: &App) -> Option<FocusHandle> {
        Some(self.term.clone())
    }
}

impl Pad {
    /// The form popup on `spot`.
    fn open_on(&mut self, spot: Spot, _: &mut Window, cx: &mut Context<Self>) {
        self.open_at(spot, "form", Outside::Close, cx)
    }

    fn open_at(
        &mut self,
        spot: Spot,
        name: &'static str,
        outside: Outside,
        cx: &mut Context<Self>,
    ) {
        let form = cx.new(|cx| Form {
            name,
            focus: cx.focus_handle(),
            keys: Rc::new(Cell::new(0)),
        });
        let asked = self.may_close.clone();
        let popup = Popup::beside(spot, form.clone())
            .focus(form.read(cx).focus.clone())
            .outside(outside)
            .may_close(move |_, _| asked.get());
        if let Some(id) = self.host.popup(popup, cx) {
            self.forms.push((id, form));
        }
    }

    /// A form taller than the window, drawn by the page as Relays' New
    /// relay is.
    fn open_tall(&mut self, spot: Spot, cx: &mut Context<Self>) {
        let view = popup::drawn(
            &cx.entity(),
            |_: &mut Self, _, _| {
                let fields =
                    div().children((0..40).map(|i| div().h(px(40.)).child(format!("Field {i}"))));
                let actions = div()
                    .debug_selector(|| "tall-actions".into())
                    .h(px(36.))
                    .child("Create");
                Some(
                    popup::form("tall-fields", fields, actions)
                        .w(px(400.))
                        .into_any_element(),
                )
            },
            cx,
        );
        self.host.popup(Popup::beside(spot, view), cx);
    }

    /// A popup whose content the page draws, holding the keyboard, as
    /// Relays' attempts are drawn from the run shown.
    fn open_held(&mut self, spot: Spot, cx: &mut Context<Self>) {
        let view = popup::drawn(
            &cx.entity(),
            |p: &mut Self, _, _| {
                (!p.gone).then(|| {
                    div()
                        .debug_selector(|| "held".into())
                        .track_focus(&p.held)
                        .size(px(200.))
                        .into_any_element()
                })
            },
            cx,
        );
        let popup = Popup::beside(spot, view).focus(self.held.clone());
        self.host.popup(popup, cx);
    }

    /// The keys the newest popup called `name` got.
    fn keys_of(&self, name: &str, cx: &App) -> usize {
        self.forms
            .iter()
            .rev()
            .find(|(_, f)| f.read(cx).name == name)
            .map(|(_, f)| f.read(cx).keys.get())
            .unwrap_or(0)
    }
}

fn corner_button(id: &'static str, outside: Outside) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .absolute()
        .w(px(80.))
        .h(px(28.))
        // Reports its press, as every kit button does.
        .child(ahjo_app_kit::pointer::watch())
        .on_popup_click(move |spot, _, cx| {
            PAD.with(|p| p.borrow().clone())
                .expect("Pad")
                .update(cx, |p, cx| p.open_at(spot, "form", outside, cx));
        })
}

impl Render for Pad {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .debug_selector(|| "term".into())
            .size_full()
            .relative()
            .track_focus(&self.term)
            .on_key_down(cx.listener(|p, _: &KeyDownEvent, _, _| p.term_keys += 1))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|p, _, window, cx| {
                    p.presses += 1;
                    window.focus(&p.term, cx);
                }),
            )
            .child(
                corner_button("open-near", Outside::Close)
                    .top(px(10.))
                    .left(px(10.)),
            )
            .child(
                corner_button("open-corner", Outside::Close)
                    .bottom(px(2.))
                    .right(px(2.)),
            )
            .child(
                corner_button("open-kept", Outside::Keep)
                    .top(px(10.))
                    .left(px(200.)),
            )
            .child(
                div()
                    .id("open-tall")
                    .debug_selector(|| "open-tall".into())
                    .absolute()
                    .top(px(10.))
                    .left(px(400.))
                    .w(px(80.))
                    .h(px(28.))
                    .on_popup_click(popup::to_page(cx.entity().downgrade(), |p, spot, _, cx| {
                        p.open_tall(spot, cx)
                    })),
            )
            .child(
                div().absolute().top(px(10.)).left(px(600.)).child(
                    pane::act(theme(cx), "more", "…")
                        .debug_selector(|| "more".into())
                        .on_popup(
                            MouseButton::Left,
                            self.host.menu_from(cx.weak_entity(), |_, _, cx| {
                                let row = |name: &'static str| {
                                    let me = cx.weak_entity();
                                    MenuRow::new(name, move |_, cx| {
                                        let _ = me.update(cx, |p, _| p.ran.push(name));
                                    })
                                };
                                vec![row("First"), row("Second")]
                            }),
                        ),
                ),
            )
    }
}

fn pad(host: Host, window: &mut Window, cx: &mut App) -> Mounted {
    mount(host, window, cx, |host, _, cx| {
        PAD.with(|p| *p.borrow_mut() = Some(cx.entity()));
        host.guard_close(&cx.entity(), |p: &Pad, _| p.dirty.clone(), cx);
        Pad {
            host,
            term: cx.focus_handle(),
            term_keys: 0,
            presses: 0,
            forms: vec![],
            may_close: Rc::new(Cell::new(true)),
            dirty: None,
            ran: vec![],
            held: cx.focus_handle(),
            gone: false,
        }
    })
}

const PAGES: &[Build] = &[pad];

fn press(cx: &mut VisualTestContext, at: gpui::Point<Pixels>) {
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    cx.run_until_parked();
    let at = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"))
        .center();
    press(cx, at);
}

fn drawn(cx: &mut VisualTestContext, selector: &'static str) -> Option<Bounds<Pixels>> {
    cx.run_until_parked();
    cx.debug_bounds(selector)
}

fn start(cx: &mut TestAppContext) -> (Entity<Shell>, &mut VisualTestContext, Entity<Pad>) {
    let node = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        format!("http://{}", l.local_addr().expect("its address"))
    };
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), None, window, cx)
    });
    cx.simulate_resize(size(px(1366.), px(768.)));
    cx.run_until_parked();
    let pad = PAD.with(|p| p.borrow().clone()).expect("Pad was made");
    let term = pad.read_with(cx, |p, _| p.term.clone());
    cx.update(|window, cx| window.focus(&term, cx));
    cx.run_until_parked();
    (shell, cx, pad)
}

/// The "…" of a head opened from the keyboard as from the mouse
/// (ahjo-f0xq): its menu starts on the first row, Escape gives the keyboard
/// back to the button, and a click opens it once, nothing lit.
#[gpui::test]
fn a_menu_button_answers_the_keyboard(cx: &mut TestAppContext) {
    let (shell, cx, pad) = start(cx);
    let key = |cx: &mut VisualTestContext, key: &'static str| {
        cx.simulate_keystrokes(key);
        let keystroke = gpui::Keystroke::parse(key).expect("a key");
        cx.simulate_event(gpui::KeyUpEvent { keystroke });
        cx.run_until_parked();
    };
    let ran = |cx: &mut VisualTestContext| pad.update(cx, |p, _| std::mem::take(&mut p.ran));
    let frame = shell.read_with(cx, |s, cx| s.hub().read(cx).frame.clone());
    let depth = |cx: &mut VisualTestContext| frame.read_with(cx, |f, _| f.stack.iter().count());

    // The page's only button that Tab stops on.
    key(cx, "tab");
    key(cx, "enter");
    assert_eq!(depth(cx), 1, "Enter opens it");
    key(cx, "enter");
    assert_eq!(ran(cx), ["First"], "its first row had the keyboard");
    assert_eq!(depth(cx), 0, "and the same Enter does not open it again");

    key(cx, "space");
    key(cx, "escape");
    assert_eq!(depth(cx), 0);
    key(cx, "space");
    key(cx, "down");
    key(cx, "enter");
    assert_eq!(
        ran(cx),
        ["Second"],
        "Escape left the keyboard on the button"
    );
    assert_eq!(pad.read_with(cx, |p, _| p.presses), 0);

    let term = pad.read_with(cx, |p, _| p.term.clone());
    cx.update(|window, cx| window.focus(&term, cx));
    click(cx, "more");
    assert_eq!(depth(cx), 1, "a click opens one menu");
    key(cx, "enter");
    assert!(ran(cx).is_empty(), "with nothing lit");
}

#[gpui::test]
fn a_popup_stands_flush_against_what_it_came_from_and_on_screen_at_1366(cx: &mut TestAppContext) {
    let (_, cx, pad) = start(cx);
    let window = Bounds::new(point(px(0.), px(0.)), size(px(1366.), px(768.)));
    let near = |a: Pixels, b: Pixels| (a - b).abs() <= px(1.);

    // Near the top left: the button outlined, the popup flush under it
    // from where it was pressed (its middle, as clicked here).
    let button = drawn(cx, "open-near").unwrap();
    click(cx, "open-near");
    let popup = drawn(cx, "popup").expect("open beside its button");
    assert!(
        near(popup.top(), button.bottom()),
        "{popup:?} flush under {button:?}"
    );
    assert!(
        near(popup.left(), button.center().x),
        "{popup:?} from the press on {button:?}"
    );
    let outline = drawn(cx, "popup-origin").expect("what it came from, outlined");
    assert!(
        near(outline.left(), button.left()) && near(outline.bottom(), button.bottom()),
        "{outline:?} on {button:?}"
    );
    cx.simulate_keystrokes("escape");
    assert!(drawn(cx, "popup").is_none() && drawn(cx, "popup-origin").is_none());

    // In the bottom right corner: it turns to stay whole on the screen,
    // still against its button.
    // The notice that no node answers stands over that corner.
    click(cx, "status-close");
    let button = drawn(cx, "open-corner").unwrap();
    click(cx, "open-corner");
    let popup = drawn(cx, "popup").expect("open beside the corner button");
    assert!(
        window.contains(&popup.origin)
            && popup.right() <= window.right()
            && popup.bottom() <= window.bottom(),
        "{popup:?} inside {window:?}"
    );
    assert!(
        popup.bottom() <= button.top() + px(1.) && button.top() - popup.bottom() < px(12.),
        "{popup:?} over {button:?}"
    );
    cx.simulate_keystrokes("escape");

    // Pressed along a long row: under the row, from where it was pressed.
    let row = Bounds::new(point(px(100.), px(200.)), size(px(800.), px(28.)));
    let at = point(px(420.), px(214.));
    pad.update_in(cx, |p, window, cx| p.open_on(Spot::on(row, at), window, cx));
    let popup = drawn(cx, "popup").unwrap();
    assert!(
        near(popup.top(), row.bottom()) && near(popup.left(), at.x),
        "{popup:?} from {at:?}"
    );
    assert!(drawn(cx, "popup-origin").is_some());
    cx.simulate_keystrokes("escape");

    // A bare point (empty ground): its corner there, nothing outlined.
    let at = point(px(500.), px(300.));
    pad.update_in(cx, |p, window, cx| p.open_on(Spot::point(at), window, cx));
    let popup = drawn(cx, "popup").unwrap();
    assert!(
        near(popup.top(), at.y) && near(popup.left(), at.x),
        "{popup:?} at {at:?}"
    );
    assert!(drawn(cx, "popup-origin").is_none(), "no invented outline");
}

#[gpui::test]
fn escape_closes_the_top_popup_only_and_the_keys_go_back(cx: &mut TestAppContext) {
    let (_, cx, pad) = start(cx);
    let term = pad.read_with(cx, |p, _| p.term.clone());

    click(cx, "open-near");
    assert!(drawn(cx, "form").is_some());
    cx.simulate_keystrokes("a");
    assert_eq!(
        pad.read_with(cx, |p, cx| p.keys_of("form", cx)),
        1,
        "the form has the keys"
    );
    assert_eq!(
        pad.read_with(cx, |p, _| p.term_keys),
        0,
        "the terminal does not"
    );

    // A second popup from inside the first.
    click(cx, "inner-open");
    assert!(drawn(cx, "inner").is_some());
    assert!(drawn(cx, "form").is_some(), "over the first");
    cx.simulate_keystrokes("escape");
    assert!(drawn(cx, "inner").is_none(), "the top one closed");
    assert!(drawn(cx, "form").is_some(), "the one under it stays");
    cx.simulate_keystrokes("b");
    assert_eq!(
        pad.read_with(cx, |p, cx| p.keys_of("form", cx)),
        2,
        "the keys went back to the form"
    );

    cx.simulate_keystrokes("escape");
    assert!(drawn(cx, "form").is_none());
    assert!(
        cx.update(|window, _| term.is_focused(window)),
        "the keys went back to the terminal"
    );
    // Escape with nothing open is the terminal's again, and so is typing.
    let before = pad.read_with(cx, |p, _| p.term_keys);
    cx.simulate_keystrokes("c escape");
    assert_eq!(pad.read_with(cx, |p, _| p.term_keys), before + 2);
    assert_eq!(
        pad.read_with(cx, |p, cx| p.keys_of("form", cx)),
        2,
        "a closed popup takes no keys"
    );
}

/// ahjo-ynug: a popup left on the stack after the page stopped drawing
/// what it shows has its keyboard focus drawn nowhere, so the keys reached
/// no element and Escape could not close it.
#[gpui::test]
fn escape_closes_a_popup_whose_focus_is_no_longer_drawn(cx: &mut TestAppContext) {
    let (_, cx, pad) = start(cx);
    cx.update(|window, cx| {
        pad.update(cx, |p, cx| {
            p.open_held(Spot::point(window.mouse_position()), cx)
        })
    });
    assert!(drawn(cx, "held").is_some());
    let held = pad.read_with(cx, |p, _| p.held.clone());
    assert!(
        cx.update(|window, _| held.is_focused(window)),
        "it has the keys"
    );

    pad.update(cx, |p, cx| {
        p.gone = true;
        cx.notify();
    });
    assert!(drawn(cx, "held").is_none());
    assert!(drawn(cx, "popup").is_some(), "its frame stays open");
    cx.simulate_keystrokes("escape");
    assert!(drawn(cx, "popup").is_none(), "Escape closed it");
}

#[gpui::test]
fn a_press_outside_closes_or_keeps_as_declared_and_reaches_nothing(cx: &mut TestAppContext) {
    let (_, cx, pad) = start(cx);
    let term = pad.read_with(cx, |p, _| p.term.clone());
    let presses = |cx: &mut VisualTestContext| pad.read_with(cx, |p, _| p.presses);
    let outside = point(px(900.), px(500.));

    // Close: the press closes it, and the page under it never hears it.
    click(cx, "open-near");
    let before = presses(cx);
    press(cx, outside);
    assert!(drawn(cx, "form").is_none(), "a press outside closed it");
    assert_eq!(presses(cx), before, "the press reached nothing under it");
    assert!(cx.update(|window, _| term.is_focused(window)));

    // Keep: the press is swallowed and it stays, with the keys.
    click(cx, "open-kept");
    let before = presses(cx);
    press(cx, outside);
    assert!(drawn(cx, "form").is_some(), "a kept popup stays");
    assert_eq!(presses(cx), before);
    cx.simulate_keystrokes("x");
    assert_eq!(pad.read_with(cx, |p, cx| p.keys_of("form", cx)), 1);
    assert_eq!(pad.read_with(cx, |p, _| p.term_keys), 0);

    // A popup that may not close now stays through Escape too.
    pad.read_with(cx, |p, _| p.may_close.set(false));
    cx.simulate_keystrokes("escape");
    assert!(drawn(cx, "form").is_some(), "it said not now");
    pad.read_with(cx, |p, _| p.may_close.set(true));
    cx.simulate_keystrokes("escape");
    assert!(drawn(cx, "form").is_none());
    assert!(cx.update(|window, _| term.is_focused(window)));

    // One that closes on a press outside but may not close now stays,
    // and the press still reaches nothing under it.
    click(cx, "open-near");
    pad.read_with(cx, |p, _| p.may_close.set(false));
    let before = presses(cx);
    press(cx, outside);
    assert!(drawn(cx, "form").is_some(), "it said not now");
    assert_eq!(presses(cx), before, "the press was swallowed");
    pad.read_with(cx, |p, _| p.may_close.set(true));
    cx.simulate_keystrokes("escape");
    assert!(drawn(cx, "form").is_none());

    // Its page closing it is not asked.
    click(cx, "open-near");
    pad.read_with(cx, |p, _| p.may_close.set(false));
    let id = pad.read_with(cx, |p, _| p.forms.last().unwrap().0);
    cx.update(|_, cx| pad.read(cx).host.clone().close_popup(id, cx));
    assert!(drawn(cx, "form").is_none());
    assert!(cx.update(|window, _| term.is_focused(window)));
}

#[gpui::test]
fn the_theme_picker_is_a_popup_beside_its_control(cx: &mut TestAppContext) {
    let (shell, cx, _) = start(cx);
    let theme =
        |cx: &mut VisualTestContext| cx.update(|_, cx| ahjo_app_kit::theme::theme(cx).direction);
    click(cx, "tab-settings");
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("settings"));
    let before = theme(cx);
    let control = drawn(cx, "setting-app-theme").expect("the theme control");
    click(cx, "setting-app-theme");
    assert!(drawn(cx, "theme-picker").is_some(), "the picker opened");
    let picker = drawn(cx, "popup").expect("in a popup");
    assert!(
        (picker.top() - control.bottom()).abs() <= px(1.),
        "{picker:?} flush under {control:?}"
    );
    // Its press is the button's inside its border.
    assert!(
        (picker.left() - control.left()).abs() < px(2.),
        "{picker:?} at {control:?}'s left"
    );
    // The keys try a theme; Escape takes it back and closes the picker.
    cx.simulate_keystrokes("down");
    assert_ne!(theme(cx), before, "down tries the next theme");
    cx.simulate_keystrokes("escape");
    assert!(drawn(cx, "theme-picker").is_none());
    assert_eq!(theme(cx), before, "Escape keeps the theme it was");
    // Enter keeps the one tried.
    click(cx, "setting-app-theme");
    cx.simulate_keystrokes("down");
    let tried = theme(cx);
    cx.simulate_keystrokes("enter");
    assert!(drawn(cx, "theme-picker").is_none());
    assert_eq!(theme(cx), tried, "Enter kept it");
}

/// A theme picked in the app ends what was said of an unknown one
/// (ahjo-k5ig, from its review).
#[gpui::test]
fn a_theme_picked_ends_what_was_said_of_an_unknown_one(cx: &mut TestAppContext) {
    let (shell, cx, _) = start(cx);
    let hub = shell.read_with(cx, |s, _| s.hub().clone());
    hub.update(cx, |h, cx| {
        h.settings.theme = "no-such-theme".into();
        h.apply_theme(cx);
    });
    assert!(drawn(cx, "status").is_some(), "the unknown theme is said");
    click(cx, "tab-settings");
    click(cx, "setting-app-theme");
    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("enter");
    assert!(drawn(cx, "status").is_none(), "a known one was picked");
}

#[gpui::test]
fn a_form_taller_than_the_window_keeps_its_actions_in_view(cx: &mut TestAppContext) {
    let (_, cx, _) = start(cx);
    click(cx, "open-tall");
    let popup = drawn(cx, "popup").expect("the form opened");
    let actions = drawn(cx, "tall-actions").expect("its actions are drawn");
    assert!(
        popup.bottom() <= px(768.),
        "{popup:?} is kept inside the window"
    );
    assert!(
        actions.top() >= popup.top() && actions.bottom() <= popup.bottom(),
        "{actions:?} stand in {popup:?}, not scrolled past its foot"
    );
}

/// Every popup shows the kit's close control at its frame's top right
/// (docs/adr/0002): a click on it closes that popup only, asks it as
/// Escape does, and the keyboard goes back where it was.
#[gpui::test]
fn its_close_control_closes_that_popup_only_and_the_keys_go_back(cx: &mut TestAppContext) {
    let (_, cx, pad) = start(cx);
    let term = pad.read_with(cx, |p, _| p.term.clone());

    click(cx, "open-near");
    click(cx, "inner-open");
    let inner = drawn(cx, "inner").expect("the inner popup");
    let close = drawn(cx, "popup-close").expect("the top popup's ×");
    assert!(
        close.left() >= inner.right() && close.top() <= inner.top() + px(8.),
        "{close:?} at the top right of {inner:?}"
    );
    click(cx, "popup-close");
    assert!(drawn(cx, "inner").is_none(), "the top one closed");
    assert!(drawn(cx, "form").is_some(), "the one under it stays");
    cx.simulate_keystrokes("a");
    assert_eq!(
        pad.read_with(cx, |p, cx| p.keys_of("form", cx)),
        1,
        "the keys went back to the form"
    );

    // A popup that may not close now stays, as through Escape.
    pad.read_with(cx, |p, _| p.may_close.set(false));
    click(cx, "popup-close");
    assert!(drawn(cx, "form").is_some(), "it said not now");
    pad.read_with(cx, |p, _| p.may_close.set(true));
    click(cx, "popup-close");
    assert!(drawn(cx, "form").is_none());
    assert!(
        cx.update(|window, _| term.is_focused(window)),
        "the keys went back to the terminal"
    );

    // A menu shows none (AH84 Q2): Escape or a press outside lets it go.
    let ran = Rc::new(Cell::new(false));
    let row = {
        let ran = ran.clone();
        ahjo_app_kit::menu::MenuRow::new("Do it", move |_, _| ran.set(true))
    };
    cx.update(|_, cx| {
        pad.read(cx)
            .host
            .clone()
            .menu_on(vec![row], Spot::point(point(px(600.), px(300.))), cx)
    });
    assert!(drawn(cx, "menu-label-Do it").is_some(), "the menu opened");
    assert!(drawn(cx, "popup-close").is_none(), "a menu has no ×");
    cx.simulate_keystrokes("escape");
    assert!(drawn(cx, "menu-label-Do it").is_none(), "Escape let it go");
    assert!(!ran.get(), "and ran nothing");
    assert!(cx.update(|window, _| term.is_focused(window)));
}

/// A layer's close control closes that layer alone, as Escape does. The
/// path picker opened from a popup: its × closes the picker, the popup
/// stays and gets the next key. The close guard: its × keeps the window
/// open, and the next key goes back to the terminal.
#[gpui::test]
fn a_layers_close_control_closes_that_layer_only_and_the_keys_go_back(cx: &mut TestAppContext) {
    let (_, cx, pad) = start(cx);
    let term = pad.read_with(cx, |p, _| p.term.clone());

    click(cx, "open-near");
    pad.update_in(cx, |p, window, cx| {
        ahjo_app_kit::widgets::path_picker::field(
            p.host.clone(),
            "Attach",
            window,
            cx,
            |_, _, _| {},
        )
    });
    let card = drawn(cx, "path-picker-card").expect("the picker in the shell's card");
    let close = drawn(cx, "path-picker-close").expect("its ×");
    assert!(
        close.right() <= card.right()
            && close.left() > card.center().x
            && close.top() <= card.top() + px(8.),
        "{close:?} at the top right of {card:?}"
    );
    click(cx, "path-picker-close");
    assert!(drawn(cx, "path-picker").is_none(), "the picker closed");
    assert!(
        drawn(cx, "form").is_some(),
        "the popup it was opened from stays"
    );
    cx.simulate_keystrokes("a");
    assert_eq!(
        pad.read_with(cx, |p, cx| p.keys_of("form", cx)),
        1,
        "the keys went back to the popup"
    );
    cx.simulate_keystrokes("escape");
    assert!(drawn(cx, "form").is_none());

    pad.update(cx, |p, _| p.dirty = Some("draft.md".into()));
    assert!(!cx.simulate_close(), "unsaved work holds the window");
    assert!(drawn(cx, "close-guard").is_some(), "and the guard asks");
    click(cx, "close-guard-close");
    assert!(drawn(cx, "close-guard").is_none(), "its × keeps editing");
    assert_eq!(cx.windows().len(), 1, "the window stays");
    let before = pad.read_with(cx, |p, _| p.term_keys);
    cx.simulate_keystrokes("b");
    assert_eq!(
        pad.read_with(cx, |p, _| p.term_keys),
        before + 1,
        "the next key reaches the terminal"
    );
    assert!(cx.update(|window, _| term.is_focused(window)));
}

/// A failure said while a layer covers the page was under it until it
/// closed (ahjo-kb7g). It stands under the layer, which gives way to it, and
/// so on none of its buttons; the page beneath keeps its size.
#[gpui::test]
fn a_failure_is_in_sight_while_a_layer_covers_the_page(cx: &mut TestAppContext) {
    let (shell, cx, pad) = start(cx);
    let frame = shell.read_with(cx, |s, cx| s.hub().read(cx).frame.clone());
    let clear = |cx: &mut VisualTestContext| {
        frame.update(cx, |f, cx| {
            f.status = None;
            cx.notify();
        })
    };
    clear(cx);
    let page = drawn(cx, "term").expect("the page");
    let pressed = Rc::new(Cell::new(0));
    let view = cx.new(|_| Covering {
        pressed: pressed.clone(),
    });
    pad.update(cx, |p, cx| p.host.layer(Layer::new("covering", view), cx));
    let whole = drawn(cx, "covering").expect("the layer");
    assert_eq!(whole.bottom(), page.bottom(), "it covers the page");

    frame.update(cx, |f, cx| f.report(Status::failure("Not sent"), cx));
    let status = drawn(cx, "status").expect("the failure");
    let layer = drawn(cx, "covering").expect("the layer");
    let act = drawn(cx, "covering-act").expect("its button");
    assert!(layer.bottom() <= status.top(), "{layer:?} over {status:?}");
    assert!(status.bottom() <= page.bottom() && act.bottom() <= layer.bottom());
    assert_eq!(drawn(cx, "term"), Some(page), "the page keeps its size");
    press(cx, act.center());
    assert_eq!(pressed.get(), 1, "its button is still pressed");
    // On top, it takes its own press: under the layer it could not.
    click(cx, "status-close");
    assert!(drawn(cx, "status").is_none(), "closed");
    assert_eq!(drawn(cx, "covering"), Some(whole), "the layer has its room");
    assert_eq!(pressed.get(), 1);
}

/// The same of a layer over the whole window, filling it or a card in its
/// middle: the failure is said once, clear of the layer, and closing it
/// closes nothing else (ahjo-o622).
#[gpui::test]
fn a_failure_is_in_sight_while_a_layer_covers_the_window(cx: &mut TestAppContext) {
    let (shell, cx, pad) = start(cx);
    let frame = shell.read_with(cx, |s, cx| s.hub().read(cx).frame.clone());
    let page = drawn(cx, "term").expect("the page");
    for is_card in [false, true] {
        frame.update(cx, |f, cx| {
            f.status = None;
            cx.notify();
        });
        let view = cx.new(|_| Covering {
            pressed: Rc::default(),
        });
        let layer = Layer::new("covering", view).cover(Cover::Window);
        let layer = match is_card {
            true => layer.card().middle().closes_outside(),
            false => layer,
        };
        pad.update(cx, |p, cx| p.host.layer(layer, cx));
        let whole = drawn(cx, "covering").expect("the layer");
        frame.update(cx, |f, cx| f.report(Status::failure("Not sent"), cx));
        let status = drawn(cx, "status").expect("the failure");
        let layer = drawn(cx, "covering").expect("the layer");
        assert!(layer.bottom() <= status.top(), "{layer:?} over {status:?}");
        assert!(status.bottom() <= px(768.));
        assert_eq!(drawn(cx, "term"), Some(page), "the page keeps its size");
        click(cx, "status-close");
        assert!(drawn(cx, "status").is_none(), "closed");
        assert_eq!(drawn(cx, "covering"), Some(whole), "the layer stays");
        // Beside the card closes it still, with the failure said.
        if is_card {
            frame.update(cx, |f, cx| f.report(Status::failure("Not sent"), cx));
            press(cx, point(px(6.), px(700.)));
            assert!(drawn(cx, "covering").is_none(), "closed from outside");
            assert!(drawn(cx, "status").is_some(), "back over the page");
        } else {
            pad.update(cx, |p, cx| p.host.close_layer("covering", cx));
        }
    }
}

/// A layer the page shows through (Peek) keeps its size and place, and so
/// do its terminal's rows and those behind it: what is said stands over the
/// corner only, and the rest of the foot is still the layer's (ahjo-a7e3).
#[gpui::test]
fn what_is_said_moves_no_layer_the_page_shows_through(cx: &mut TestAppContext) {
    let (shell, cx, pad) = start(cx);
    let frame = shell.read_with(cx, |s, cx| s.hub().read(cx).frame.clone());
    let page = drawn(cx, "term").expect("the page");
    let pressed = Rc::new(Cell::new(0));
    let view = cx.new(|_| Covering {
        pressed: pressed.clone(),
    });
    let layer = Layer::new("covering", view).see_through();
    pad.update(cx, |p, cx| p.host.layer(layer, cx));
    frame.update(cx, |f, cx| {
        f.status = None;
        cx.notify();
    });
    let whole = drawn(cx, "covering").expect("the layer");

    frame.update(cx, |f, cx| f.report(Status::new("A command asks"), cx));
    let status = drawn(cx, "status").expect("what is said");
    assert_eq!(drawn(cx, "covering"), Some(whole), "it keeps its room");
    assert_eq!(drawn(cx, "term"), Some(page), "and the page its own");
    assert!(status.bottom() <= page.bottom() && status.right() <= page.right());
    // Beside the notice nothing lies over the foot.
    press(cx, point(status.left() - px(20.), status.center().y));
    assert_eq!(pressed.get(), 1, "the layer hears a press beside it");
    // On top of the layer, it takes its own.
    click(cx, "status-close");
    assert!(drawn(cx, "status").is_none(), "closed");
    assert_eq!(pressed.get(), 1);
}

/// A layer that is one button to its foot, where notices stand.
struct Covering {
    pressed: Rc<Cell<usize>>,
}

impl Render for Covering {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let pressed = self.pressed.clone();
        div()
            .debug_selector(|| "covering".into())
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .child(
                div()
                    .id("covering-act")
                    .debug_selector(|| "covering-act".into())
                    .w_full()
                    .h(px(40.))
                    .on_click(move |_, _, _| pressed.set(pressed.get() + 1)),
            )
    }
}

/// A file dropped anywhere over the path picker's room is picked, beside
/// its card as on it, as it was before the kit drew the card.
#[gpui::test]
fn a_file_dropped_beside_the_pickers_card_is_picked(cx: &mut TestAppContext) {
    let (_, cx, pad) = start(cx);
    let picked: std::rc::Rc<std::cell::RefCell<Vec<std::path::PathBuf>>> = Default::default();
    for beside in [true, false] {
        let into = picked.clone();
        pad.update_in(cx, |p, window, cx| {
            ahjo_app_kit::widgets::path_picker::field(
                p.host.clone(),
                "Attach",
                window,
                cx,
                move |_, paths, _| into.borrow_mut().extend(paths),
            )
        });
        let card = drawn(cx, "path-picker-card").expect("the picker in the shell's card");
        let at = if beside {
            gpui::point(card.left() - px(40.), card.center().y)
        } else {
            card.center()
        };
        let file = std::path::PathBuf::from(format!("/tmp/dropped-{beside}.txt"));
        cx.simulate_event(gpui::FileDropEvent::Entered {
            position: at,
            paths: gpui::ExternalPaths(std::iter::once(file.clone()).collect()),
        });
        cx.simulate_event(gpui::FileDropEvent::Submit { position: at });
        cx.run_until_parked();
        assert_eq!(
            picked.borrow().last(),
            Some(&file),
            "dropped {} the card, it is picked",
            if beside { "beside" } else { "on" }
        );
        assert!(drawn(cx, "path-picker").is_none(), "and the picker closes");
    }
}

/// A menu row's act runs after the menu has closed, so a form it opens
/// stands on its own and has the keys: the pick from the keyboard, as
/// from the pointer.
#[gpui::test]
fn a_picked_menu_row_can_open_a_form_and_type_there(cx: &mut TestAppContext) {
    let (_, cx, pad) = start(cx);
    for by_key in [false, true] {
        let row = {
            let pad = pad.downgrade();
            ahjo_app_kit::menu::MenuRow::new("New", move |window, cx| {
                let at = Spot::point(window.mouse_position());
                let _ = pad.update(cx, |p, cx| p.open_at(at, "form", Outside::Keep, cx));
            })
        };
        cx.update(|_, cx| {
            let host = pad.read(cx).host.clone();
            if by_key {
                host.menu_keyed(vec![row], Spot::point(point(px(600.), px(300.))), cx)
            } else {
                host.menu_on(vec![row], Spot::point(point(px(600.), px(300.))), cx)
            }
        });
        if by_key {
            cx.simulate_keystrokes("enter");
        } else {
            click(cx, "menu-row-0");
        }
        assert!(drawn(cx, "menu-label-New").is_none(), "the menu closed");
        assert!(drawn(cx, "form").is_some(), "the form opened");
        let before = pad.read_with(cx, |p, cx| p.keys_of("form", cx));
        cx.simulate_keystrokes("a");
        assert_eq!(
            pad.read_with(cx, |p, cx| p.keys_of("form", cx)),
            before + 1,
            "the keys are the form's"
        );
        cx.simulate_keystrokes("escape");
        assert!(drawn(cx, "form").is_none());
        pad.update(cx, |p, _| p.forms.clear());
    }
}

/// A row's key picks it in its menu; a held key's repeats never pick, so
/// holding the key of a destructive row arms it at most, never runs it.
#[gpui::test]
fn a_held_key_never_runs_the_destructive_row_it_armed(cx: &mut TestAppContext) {
    let (_, cx, pad) = start(cx);
    let ran = Rc::new(Cell::new(false));
    let row = {
        let ran = ran.clone();
        ahjo_app_kit::menu::MenuRow::new("Kill", move |_, _| ran.set(true))
            .danger()
            .key("k")
    };
    cx.update(|_, cx| {
        let host = pad.read(cx).host.clone();
        host.menu_on(vec![row], Spot::point(point(px(600.), px(300.))), cx)
    });
    assert!(drawn(cx, "menu-key-Kill").is_some(), "its key at its head");
    cx.simulate_keystrokes("k");
    assert!(drawn(cx, "menu-armed").is_some(), "armed");
    for _ in 0..3 {
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: gpui::Keystroke::parse("k").unwrap(),
            is_held: true,
            prefer_character_input: false,
        });
    }
    cx.run_until_parked();
    assert!(!ran.get(), "the repeats ran nothing");
    assert!(drawn(cx, "menu-armed").is_some(), "still asking");
    cx.simulate_keystrokes("k");
    assert!(ran.get(), "a second press runs it");
}

#[gpui::test]
fn the_tab_bars_menus_hang_from_their_tabs_and_answer_their_letters(cx: &mut TestAppContext) {
    let (shell, cx, _) = start(cx);
    // Narrow enough that Settings waits under More.
    cx.simulate_resize(size(px(260.), px(600.)));
    let more = drawn(cx, "tab-more").expect("More, in a narrow window");
    click(cx, "tab-more");
    let menu = drawn(cx, "popup").expect("More's menu");
    assert!(
        (menu.top() - more.bottom()).abs() <= px(1.),
        "{menu:?} under {more:?}"
    );
    assert!(
        drawn(cx, "menu-key-Settings").is_some(),
        "Settings has its letter"
    );
    cx.simulate_keystrokes("s");
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("settings"));

    // Keys: its menu turns the shortcuts off by its letter.
    cx.simulate_resize(size(px(1366.), px(768.)));
    let keys = drawn(cx, "keys-toggle").expect("Keys").center();
    cx.simulate_mouse_down(keys, gpui::MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(keys, gpui::MouseButton::Right, Modifiers::none());
    assert!(drawn(cx, "menu-key-Shortcuts on").is_some(), "its letter");
    let on =
        |cx: &mut VisualTestContext| shell.read_with(cx, |s, cx| s.hub().read(cx).settings.keys);
    assert!(on(cx));
    cx.simulate_keystrokes("o");
    cx.run_until_parked();
    assert!(!on(cx), "O turned them off");
}

/// A thing's tooltip keeps quiet while a popup it opened stands: over the
/// thing, nothing is said; elsewhere, or once it closed, tooltips speak.
#[gpui::test]
fn a_tooltip_never_covers_what_its_thing_opened(cx: &mut TestAppContext) {
    let (_, cx, pad) = start(cx);
    let thing = Bounds::new(point(px(100.), px(200.)), size(px(120.), px(28.)));
    let quiet_at = |cx: &mut VisualTestContext, at: gpui::Point<Pixels>| {
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| ahjo_app_kit::pointer::quiet(window, cx))
    };
    let on = point(px(150.), px(214.));
    assert!(!quiet_at(cx, on), "nothing open yet");
    pad.update_in(cx, |p, window, cx| {
        p.open_on(Spot::thing(thing), window, cx)
    });
    assert!(drawn(cx, "popup").is_some());
    assert!(quiet_at(cx, on), "over the thing its popup came from");
    assert!(!quiet_at(cx, point(px(700.), px(600.))), "elsewhere");
    cx.simulate_keystrokes("escape");
    assert!(!quiet_at(cx, on), "once it closed");
}
