//! A stand-in for Files in a test's app, and pressing a link in prose.

use ahjo_app_kit::{Ask, Host, Mounted, Page, ask::Answers, mount};
use ahjo_testkit::app::until;
use gpui::{
    AnyElement, App, AppContext, Context, IntoElement, Modifiers, MouseButton, ParentElement,
    Render, VisualTestContext, Window, div, point, px,
};
use std::sync::{Arc, Mutex};

/// What the toy Files page was asked, in this test's app.
#[derive(Clone, Default)]
pub struct Asked(pub Arc<Mutex<Vec<Ask>>>);
impl gpui::Global for Asked {}

impl Asked {
    pub fn len(&self) -> usize {
        self.0.lock().unwrap().len()
    }
    pub fn last(&self) -> Option<Ask> {
        self.0.lock().unwrap().last().cloned()
    }
}

/// Stands in for Files, and for Sessions where a send's session is opened:
/// it answers an ask to open or reveal a path or a session and
/// keeps it, and one beside opens a panel, as Files does.
struct ToyFiles(Host, Asked);
struct Opened;
impl Render for Opened {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child("Opened file")
    }
}
impl ahjo_app_kit::panel::PanelView for Opened {
    fn label(&self, _: &gpui::App) -> gpui::SharedString {
        "Opened file".into()
    }
    fn head(&mut self, _: &mut Window, _: &mut Context<Self>) -> AnyElement {
        div().child("Opened file").into_any_element()
    }
}
impl Render for ToyFiles {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
impl Page for ToyFiles {
    const ID: &'static str = "toy-files";
    const TITLE: &'static str = "Files";
    const ANSWERS: &'static [Answers] = &[
        Answers::OpenPath,
        Answers::Reveal("path"),
        Answers::Reveal("session"),
    ];
    fn answer(&mut self, ask: Ask, _: &'static str, _: &mut Window, cx: &mut Context<Self>) {
        if ask.beside() {
            let view = cx.new(|_| Opened);
            self.0
                .show_panel(ahjo_app_kit::panel::Panel::new("file", view), cx);
        }
        self.1.0.lock().unwrap().push(ask);
    }
}

/// The toy Files page, answering into the app's [`Asked`], which the test
/// sets as a global first.
pub fn toy_files(host: Host, window: &mut Window, cx: &mut App) -> Mounted {
    let asked = cx.global::<Asked>().clone();
    mount(host, window, cx, |host, _, _| ToyFiles(host, asked))
}

/// Presses along the first line of the text drawn as `selector`, as a
/// hand does (the pointer comes, a press, a frame, a release), until a
/// press lands on a link and Files is asked something new.
pub fn press_link(cx: &mut VisualTestContext, selector: &'static str, asked: &Asked) {
    until(cx, "the text", |cx| cx.debug_bounds(selector).is_some());
    let text = cx.debug_bounds(selector).unwrap();
    let before = asked.len();
    let y = text.top() + px(5.);
    let mut x = text.left() + px(2.);
    while x < text.right() && asked.len() == before {
        let at = point(x, y);
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.run_until_parked();
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        x += px(4.);
    }
    assert!(asked.len() > before, "no link along {selector}");
}
