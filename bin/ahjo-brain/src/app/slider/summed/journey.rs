//! Asking what days added up to, with a stand-in for the coding agent: all
//! else is asked of the test's own brain.

use super::*;
use crate::app::journey::{gone, open, shown};
use crate::app::slider::journey::{
    birch_in_place_of_tides, counted, day, list, on, open_days, rest, titles, with, worked_on,
};
use crate::brain::made::Made;
use ahjo_app_kit::link::http;
use ahjo_app_kit::link::server::runtime;
use ahjo_app_kit::release::SERVER;
use ahjo_brain_contract::pages::AGENT_FAILED;
use ahjo_testkit::app::{bounds, click, until};
use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use gpui::{TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use std::sync::{Mutex, MutexGuard};

/// What the stand-in was asked and answers.
#[derive(Default)]
struct Says {
    /// None while it writes.
    answer: Option<(u16, Value)>,
    asked: Vec<Value>,
    /// How many left before they had an answer.
    left: usize,
    /// It goes away while it writes.
    hangs_up: bool,
}

#[derive(Clone)]
struct Agent {
    url: String,
    says: Arc<Mutex<Says>>,
}

impl Agent {
    /// Before the server at `url`, answering for its agent.
    fn before(url: &str) -> Agent {
        let says: Arc<Mutex<Says>> = Arc::default();
        let (state, url) = (says.clone(), url.to_owned());
        let answer = move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| async move {
            if uri.path() == "/api/call/span_sum_up" {
                return write(&state, &body).await;
            }
            let named = |name| headers.get(name).map(|it| it.to_str().unwrap().to_owned());
            let named: Vec<(&str, String)> =
                (named(SERVER).map(|it| (SERVER, it))).into_iter().collect();
            let named: Vec<(&str, &str)> = named.iter().map(|(a, b)| (*a, b.as_str())).collect();
            let sent = (!body.is_empty()).then_some(("application/json", &*body));
            let within = std::time::Duration::from_secs(20);
            let path = uri.path_and_query().unwrap().as_str();
            let (status, said) = http::send(&url, method.as_str(), path, &named, sent, within)
                .await
                .unwrap_or_else(|e| (502, e.to_string().into_bytes()));
            (StatusCode::from_u16(status).unwrap(), said)
        };
        let listener = runtime().block_on(tokio::net::TcpListener::bind("127.0.0.1:0"));
        let listener = listener.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = axum::Router::new().fallback(answer);
        runtime().spawn(async move { axum::serve(listener, app).await.unwrap() });
        Agent { url, says }
    }

    fn says(&self) -> MutexGuard<'_, Says> {
        self.says.lock().unwrap()
    }

    fn answers(&self, status: u16, said: Value) {
        self.says().answer = Some((status, said));
    }

    fn asked(&self) -> usize {
        self.says().asked.len()
    }
}

/// Counts a caller that leaves before it has an answer.
struct Waits(Option<Arc<Mutex<Says>>>);

impl Drop for Waits {
    fn drop(&mut self) {
        if let Some(says) = self.0.take() {
            says.lock().unwrap().left += 1;
        }
    }
}

async fn write(says: &Arc<Mutex<Says>>, asked: &[u8]) -> (StatusCode, Vec<u8>) {
    let asked = serde_json::from_slice(asked).unwrap();
    says.lock().unwrap().asked.push(asked);
    if says.lock().unwrap().hangs_up {
        // Ends the connection's task, and so the connection, with no answer.
        std::panic::resume_unwind(Box::new(()));
    }
    let mut waits = Waits(Some(says.clone()));
    loop {
        let answer = says.lock().unwrap().answer.clone();
        if let Some((status, said)) = answer {
            waits.0 = None;
            return (
                StatusCode::from_u16(status).unwrap(),
                said.to_string().into_bytes(),
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

fn stated(text: &str, path: &str, title: &str, is_there: bool, quote: &str) -> Value {
    json!({"text": text, "path": path, "title": title, "is_there": is_there, "quote": quote})
}

fn summed(changed: Value, new: Value, unsupported: usize) -> Value {
    let unsupported = vec![json!({"text": "Made up.", "why": ["no such words"]}); unsupported];
    json!({
        "span": {"from": on(6), "to": on(0), "zone": "UTC"},
        "changed": changed, "new": new, "unsupported": unsupported,
        "read": {"pages": 3, "cut": [], "left_out": ["wood/elm.md"], "desk_records": 1,
            "inbox": 0, "unchanged": 0, "reordered": 0},
    })
}

/// Of the last seven days of [`worked_on`].
fn of_the_week() -> Value {
    let tides = |text, quote| stated(text, "sea/tides.md", "Tides", true, quote);
    summed(
        json!([
            {"was": tides("The tide turns twice.", "Twice a day."),
             "now": tides("It turns four times.", "Four times a day.")},
            {"was": stated("A bowline is the knot.", "sea/knots.md", "Knots", false, "Bowline.")},
        ]),
        json!([stated(
            "Kelp grows fast.",
            "sea/kelp.md",
            "Kelp",
            true,
            "Grows fast."
        )]),
        1,
    )
}

fn opened<'a>(
    (made, agent): (&Made, &Agent),
    cx: &'a mut TestAppContext,
) -> (Entity<BrainApp>, &'a mut VisualTestContext) {
    let (app, cx) = open((made, &agent.url), 1600., None, cx);
    open_days(&app, cx);
    counted(&app, cx);
    (app, cx)
}

fn choose(app: &Entity<BrainApp>, (from, to): (Day, Day), cx: &mut VisualTestContext) {
    let days = Range::between(day(from), day(to));
    app.update(cx, |a, cx| a.choose_days(Some(days), cx));
    counted(app, cx);
}

/// The words underlined on the page opened.
fn pointed_out(app: &Entity<BrainApp>, cx: &mut VisualTestContext) -> Vec<String> {
    until(cx, "what changed", |cx| {
        rest(cx);
        bounds(cx, "old-and-new").is_some()
    });
    with(app, cx, |s| {
        let change = s.opened.as_ref().unwrap().change.clone().unwrap().unwrap();
        let rows = change.words.as_ref().unwrap().rows();
        let words = change.quoted.iter();
        words
            .map(|(at, words)| rows[*at].text[words.clone()].to_owned())
            .collect()
    })
}

/// Nothing is written until it is asked for, and then once: each statement
/// opens its page at the words it rests on, the pages are one act away, and
/// the days come back to have their answer still.
#[gpui::test]
fn what_days_added_up_to_is_asked_for_once(cx: &mut TestAppContext) {
    let made = worked_on();
    let server = made.serve();
    let agent = Agent::before(&server.url);
    agent.answers(200, of_the_week());
    let (app, cx) = opened((&made, &agent), cx);
    assert_eq!(agent.asked(), 0, "nobody asked yet");

    click(cx, "sum-up");
    shown(cx, "summed");
    let span = json!({"from": on(6), "to": on(0), "zone": with(&app, cx, |s| s.zone.clone())});
    assert_eq!(agent.says().asked, [json!({"span": span})]);
    assert!(bounds(cx, "changed").is_none(), "in the list's place");
    let ringed = app.read_with(cx, |a, _| {
        let data = a.data.as_ref().unwrap();
        let mut ringed: Vec<String> = (a.slider().unwrap().lit(data).ringed.iter())
            .map(|page| data.corpus.pages[*page].title.clone())
            .collect();
        ringed.sort();
        ringed
    });
    assert_eq!(ringed, ["Kelp", "Tides"]);

    for (at, words) in ["Twice a day", "Four times a day", "Bowline", "Grows fast"]
        .into_iter()
        .enumerate()
    {
        click(
            cx,
            ["statement-0", "statement-1", "statement-2", "statement-3"][at],
        );
        assert_eq!(pointed_out(&app, cx), [words]);
        click(cx, "back-to-days");
        shown(cx, "summed");
    }

    click(cx, "sum-all");
    shown(cx, "changed");
    assert_eq!(titles(&list(&app, cx).pages), ["Tides", "Kelp", "Knots"]);
    choose(&app, (3, 0), cx);
    assert!(bounds(cx, "summed").is_none());
    // The answer kept is of other days than these.
    click(cx, "sum-up");
    shown(cx, "summed");
    assert_eq!(agent.asked(), 2);
    let from = agent.says().asked[1]["span"]["from"].clone();
    assert_eq!(from, json!(on(3)));
    choose(&app, (6, 0), cx);
    assert!(bounds(cx, "summed").is_none(), "it comes when asked for");
    click(cx, "sum-up");
    shown(cx, "summed");
    assert_eq!(agent.asked(), 2);

    // The keys walk it, and step back out of it.
    cx.simulate_keystrokes("down down enter");
    assert_eq!(pointed_out(&app, cx), ["Four times a day"]);
    cx.simulate_keystrokes("escape");
    shown(cx, "summed");
    cx.simulate_keystrokes("escape");
    shown(cx, "changed");
    cx.simulate_keystrokes("escape");
    gone(cx, "timeline");
}

/// The list can be used while the answer is written. Other days chosen,
/// Stop, Escape and closing the timeline each end the agent, and what it
/// would have said is shown for no other days.
#[gpui::test]
fn leaving_the_days_ends_the_writing(cx: &mut TestAppContext) {
    let made = worked_on();
    let server = made.serve();
    let agent = Agent::before(&server.url);
    let (app, cx) = opened((&made, &agent), cx);
    let begins = |n: usize, cx: &mut VisualTestContext| {
        click(cx, "sum-up");
        shown(cx, "sum-writes");
        until(cx, "the agent", |_| agent.asked() == n);
    };
    let ended = |n: usize, cx: &mut VisualTestContext| {
        until(cx, "the agent's end", |_| agent.says().left == n);
    };
    begins(1, cx);
    click(cx, "changed-0");
    assert!(pointed_out(&app, cx).is_empty());
    click(cx, "back-to-days");
    shown(cx, "sum-writes");
    assert_eq!(agent.says().left, 0);
    choose(&app, (3, 0), cx);
    ended(1, cx);
    assert!(bounds(cx, "sum-writes").is_none());

    begins(2, cx);
    click(cx, "sum-stop");
    ended(2, cx);
    shown(cx, "sum-up");

    begins(3, cx);
    cx.simulate_keystrokes("escape");
    ended(3, cx);
    shown(cx, "changed");

    begins(4, cx);
    click(cx, "close-timeline");
    ended(4, cx);
    app.read_with(cx, |a, _| assert!(a.sums.is_empty()));
}

/// A list the hand is in is not taken from under it.
#[gpui::test]
fn an_answer_waits_for_a_list_in_use(cx: &mut TestAppContext) {
    let made = worked_on();
    let server = made.serve();
    let agent = Agent::before(&server.url);
    let (app, cx) = opened((&made, &agent), cx);
    click(cx, "sum-up");
    let row = shown(cx, "changed-1").center();
    cx.simulate_mouse_move(row, None, gpui::Modifiers::none());
    agent.answers(200, of_the_week());
    until(cx, "the answer", |cx| {
        app.read_with(cx, |a, _| !a.sums.is_empty())
    });
    shown(cx, "changed");
    click(cx, "sum-up");
    shown(cx, "summed");
    assert_eq!(agent.asked(), 1);
}

/// Each way there is no answer says which it is, and it can be asked for
/// again.
#[gpui::test]
fn having_no_answer_says_why(cx: &mut TestAppContext) {
    let made = worked_on();
    let server = made.serve();
    let agent = Agent::before(&server.url);
    let (app, cx) = opened((&made, &agent), cx);
    let refuses = |code: &str, message: &str| {
        agent.answers(502, json!({"error": {"code": code, "message": message}}));
    };
    let why = |cx: &mut VisualTestContext, words: &str| {
        until(cx, words, |cx| {
            with(&app, cx, |s| match &s.summing {
                Summing::Failed(error) => super::why(error) == words,
                _ => false,
            })
        });
        shown(cx, "sum-failed");
        shown(cx, "changed");
    };
    refuses(
        AGENT_FAILED,
        "Claude Code gave no answer in 120 s. brain days needs no agent",
    );
    click(cx, "sum-up");
    why(
        cx,
        "This was not written: Claude Code gave no answer in 120 s.",
    );
    refuses(
        NO_AGENT,
        "this needs a coding agent on the brain's computer. Its settings name claude \
         ([brain.ask]), which is not installed there. Install it there and sign in, or use \
         brain days",
    );
    click(cx, "sum-again");
    why(
        cx,
        "This needs a coding agent on the brain's computer. Its settings name claude, which is \
         not installed there. Install it there and sign in.",
    );
    refuses("unknown_command", "there is no command span_sum_up");
    click(cx, "sum-again");
    until(cx, "an older server", |cx| {
        with(
            &app,
            cx,
            |s| matches!(&s.summing, Summing::Failed(error) if error.code == OLDER),
        )
    });

    // What could not be shown to be true is not the same as nothing.
    agent.answers(200, summed(json!([]), json!([]), 2));
    click(cx, "sum-again");
    shown(cx, "sum-nothing");
    let said = |unsupported| {
        let said = summed(json!([]), json!([]), unsupported);
        serde_json::from_value::<SpanSummed>(said).unwrap()
    };
    assert_eq!(
        nothing(&said(2)).unwrap(),
        "An answer was written, but the pages do not support any of it, so it is not shown."
    );
    assert_eq!(
        nothing(&said(0)).unwrap(),
        "Nothing that was true stopped being so, and nothing new stood out."
    );
    let asked = agent.asked();
    agent.answers(200, of_the_week());
    click(cx, "sum-again");
    shown(cx, "statement-0");
    assert_eq!(agent.asked(), asked + 1);
}

/// Nothing was being saved, so nothing is said of saving.
#[gpui::test]
fn a_connection_lost_while_it_writes_can_be_tried_again(cx: &mut TestAppContext) {
    let made = worked_on();
    let server = made.serve();
    let agent = Agent::before(&server.url);
    agent.says().hangs_up = true;
    let (app, cx) = opened((&made, &agent), cx);
    click(cx, "sum-up");
    shown(cx, "sum-failed");
    let said = with(&app, cx, |s| match &s.summing {
        Summing::Failed(error) => super::why(error),
        _ => String::new(),
    });
    assert_eq!(
        said,
        "The connection to the brain was lost before an answer came."
    );
    agent.says().hangs_up = false;
    agent.answers(200, of_the_week());
    click(cx, "sum-again");
    shown(cx, "summed");
}

/// The second click of a double click comes before the first is drawn.
#[gpui::test]
fn asking_twice_starts_one_agent(cx: &mut TestAppContext) {
    let made = worked_on();
    let server = made.serve();
    let agent = Agent::before(&server.url);
    let (app, cx) = opened((&made, &agent), cx);
    click(cx, "sum-up");
    until(cx, "the agent", |_| agent.asked() == 1);
    app.update(cx, |a, cx| a.see_sum(cx));
    cx.run_until_parked();
    agent.answers(200, of_the_week());
    shown(cx, "summed");
    assert_eq!((agent.asked(), agent.says().left), (1, 0));
}

/// Up from the first row is the question over the list, and Enter asks it.
/// In an answer the same keys ask again.
#[gpui::test]
fn the_question_is_reached_from_the_list_with_the_keys(cx: &mut TestAppContext) {
    let made = worked_on();
    let server = made.serve();
    let agent = Agent::before(&server.url);
    agent.answers(200, summed(json!([]), json!([]), 1));
    let (app, cx) = opened((&made, &agent), cx);
    cx.simulate_keystrokes("down up down");
    assert!(
        with(&app, cx, |s| s.lit.lit().is_some()),
        "back in the list"
    );
    cx.simulate_keystrokes("up enter");
    until(cx, "the agent", |_| agent.asked() == 1);
    shown(cx, "sum-nothing");
    agent.answers(200, of_the_week());
    cx.simulate_keystrokes("up enter");
    until(cx, "the agent again", |_| agent.asked() == 2);
    shown(cx, "statement-0");
}

/// The page that a statement is of opens, though another has its path now.
#[gpui::test]
fn a_statement_of_a_deleted_page_opens_that_page(cx: &mut TestAppContext) {
    let made = birch_in_place_of_tides();
    let server = made.serve();
    let agent = Agent::before(&server.url);
    let tides = |is_there| {
        let was = stated(
            "The tide turned twice.",
            "sea/tides.md",
            "Tides",
            is_there,
            "Twice a day.",
        );
        let kelp = stated("Kelp is new.", "sea/kelp.md", "Kelp", true, "Grows fast.");
        summed(json!([{ "was": was }]), json!([kelp]), 0)
    };
    // As a server says it that looks at the path alone.
    agent.answers(200, tides(true));
    let (app, cx) = opened((&made, &agent), cx);
    click(cx, "sum-up");
    shown(cx, "statement-0");
    shown(cx, "statement-0-deleted");
    assert!(bounds(cx, "statement-1-deleted").is_none());
    let ringed = app.read_with(cx, |a, _| {
        let data = a.data.as_ref().unwrap();
        a.slider().unwrap().lit(data).ringed.len()
    });
    assert_eq!(ringed, 1, "Kelp, and not Birch");
    click(cx, "statement-0");
    assert_eq!(pointed_out(&app, cx), ["Twice a day"]);
    with(&app, cx, |s| {
        let opened = s.opened.as_ref().unwrap();
        let change = opened.change.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(opened.title, "Tides");
        assert!(change.says[0].starts_with("Deleted on"), "{change:?}");
    });
}

/// Words that are not on the page are said to be missing, and other days
/// have no words to look for.
#[gpui::test]
fn a_quote_is_of_its_days_and_said_when_missing(cx: &mut TestAppContext) {
    let made = worked_on();
    let server = made.serve();
    let agent = Agent::before(&server.url);
    let tides = |text, quote| stated(text, "sea/tides.md", "Tides", true, quote);
    let new = json!([
        tides("It turns four times.", "Four times a day."),
        tides("It turns nine times.", "Nine times a day."),
    ]);
    agent.answers(200, summed(json!([]), new, 0));
    let (app, cx) = opened((&made, &agent), cx);
    click(cx, "sum-up");
    shown(cx, "summed");
    click(cx, "statement-0");
    assert_eq!(pointed_out(&app, cx), ["Four times a day"]);
    assert!(bounds(cx, "quote-missing").is_none());
    // On these days too the page came to say so.
    choose(&app, (4, 0), cx);
    assert!(pointed_out(&app, cx).is_empty(), "words of other days");
    assert!(bounds(cx, "quote-missing").is_none());

    choose(&app, (6, 0), cx);
    click(cx, "back-to-days");
    click(cx, "sum-up");
    shown(cx, "summed");
    click(cx, "statement-1");
    assert!(pointed_out(&app, cx).is_empty());
    shown(cx, "quote-missing");
}

/// Days whose pages changed since say so, and can be asked about again.
#[gpui::test]
fn an_answer_older_than_its_days_says_so(cx: &mut TestAppContext) {
    let made = worked_on();
    let server = made.serve();
    let agent = Agent::before(&server.url);
    agent.answers(200, of_the_week());
    let (app, cx) = opened((&made, &agent), cx);
    click(cx, "sum-up");
    shown(cx, "summed");
    assert!(bounds(cx, "sum-outdated").is_none());
    made.put_on(&on(1), "sea/kelp.md", "# Kelp\n\nGrows slowly.\n", "Kelp");
    app.update(cx, |a, cx| a.ask_of_days(cx));
    until(cx, "that it is outdated", |cx| {
        rest(cx);
        bounds(cx, "sum-outdated").is_some()
    });
    // The keys never stand on what asks again where it cannot be seen.
    cx.simulate_resize(gpui::size(px(760.), px(460.)));
    cx.simulate_keystrokes("end");
    cx.run_until_parked();
    cx.simulate_keystrokes("home");
    cx.run_until_parked();
    let sheet = bounds(cx, "summed").unwrap();
    let anew = |cx: &mut VisualTestContext| bounds(cx, "sum-anew").unwrap();
    assert!(anew(cx).top() < sheet.top(), "it is in view already");
    cx.simulate_keystrokes("up");
    cx.run_until_parked();
    assert!(anew(cx).top() >= sheet.top(), "it is out of view");
    click(cx, "sum-anew");
    until(cx, "the new answer", |cx| {
        agent.asked() == 2 && bounds(cx, "summed").is_some()
    });
    assert!(bounds(cx, "sum-outdated").is_none());
    app.read_with(cx, |a, _| assert_eq!(a.sums.len(), 1));
}

/// Where the sheet hides the sky, nothing else draws the next frame.
#[gpui::test]
fn the_keys_bring_a_statement_into_view(cx: &mut TestAppContext) {
    let made = worked_on();
    let server = made.serve();
    let agent = Agent::before(&server.url);
    agent.answers(200, of_the_week());
    let (_, cx) = opened((&made, &agent), cx);
    cx.simulate_resize(gpui::size(px(760.), px(460.)));
    click(cx, "sum-up");
    let sheet = shown(cx, "summed");
    let last = shown(cx, "statement-3");
    assert!(last.bottom() > sheet.bottom(), "there is no need to scroll");
    cx.simulate_keystrokes("end");
    cx.run_until_parked();
    let last = bounds(cx, "statement-3").unwrap();
    assert!(last.bottom() <= sheet.bottom(), "{last:?} in {sheet:?}");
}

/// A quote is found though the page marks it up and breaks its lines
/// elsewhere, at its own end of the days, and where it changed.
#[test]
fn a_quote_is_found_in_the_words_shown() {
    let was = "Oak is cheap.\nSame here.\n";
    let is = "Oak is\n**very** dear, says [[alder]].\nSame here.\nAnd so\nSame here.\n";
    let rows = Merge::of(was, was, is).rows();
    let words = |quote: &str, is_was| -> Vec<String> {
        let words = quote.to_owned();
        (find(&rows, &Quote { words, is_was }).into_iter())
            .map(|(row, at)| rows[row].text[at].to_owned())
            .collect()
    };
    assert_eq!(
        words("Oak is very dear, says alder.", false),
        ["Oak is", "very** dear, says [[alder"]
    );
    assert_eq!(words("Oak is cheap", true), ["Oak is cheap"]);
    assert!(words("Oak is cheap", false).is_empty());
    assert!(words("Elm", false).is_empty() && words("…", false).is_empty());
    let same = find(
        &rows,
        &Quote {
            words: "Same here.".into(),
            is_was: false,
        },
    );
    assert_eq!(rows[same[0].0].sign, Sign::Came, "{rows:?}");
}

/// What the header alone says is found there, though the text differs too.
#[test]
fn a_quote_of_the_header_shows_the_header() {
    let then =
        |summary: &str, text: &str| format!("---\nsummary: {summary}\n---\n# Oak\n\n{text}\n");
    let told = json!({
        "span": {"zone": "UTC"}, "commits": [], "reordered": 0,
        "pages": [{"path": "oak.md", "title": "Oak", "became": "changed", "is_desk": false,
            "commits": ["a"], "before": then("Oak is cheap", "One."),
            "after": then("Oak is dear", "Two.")}],
    });
    let told: SpanShown = serde_json::from_value(told).unwrap();
    let key = Key {
        path: "oak.md".into(),
        nth: 0,
    };
    let change = |words: &str| {
        let quote = Quote {
            words: words.into(),
            is_was: false,
        };
        Change::new(told.clone(), &key, Some(&quote), 0)
    };
    let rows = |change: &Change| change.words.as_ref().unwrap().rows();
    let header = change("Oak is dear");
    let (row, at) = header.quoted[0].clone();
    assert_eq!(&rows(&header)[row].text[at], "Oak is dear");
    let text = change("Two.");
    assert_eq!(text.quoted.len(), 1);
    assert!(rows(&text).iter().all(|it| !it.text.contains("summary")));
}

#[test]
fn what_is_left_out_is_said_once() {
    let said: SpanSummed = serde_json::from_value(of_the_week()).unwrap();
    assert_eq!(
        left_out(&said).unwrap(),
        "There was not room for all the changes: 1 page was not read. The records of your desk \
         answers were not read. 1 statement was left out: the pages do not support it."
    );
    let mut reordered = said;
    reordered.read = Default::default();
    reordered.unsupported.clear();
    reordered.read.pages = 3;
    assert_eq!(left_out(&reordered), None);
    reordered.read.reordered = 2;
    assert_eq!(
        left_out(&reordered).unwrap(),
        "2 reorganisations of many pages at once were not read."
    );
}

/// Where no page was read, why not; and that no page says anything else only
/// where that is all.
#[test]
fn nothing_read_says_why() {
    let of = |unchanged, inbox, desk_records, reordered| {
        let mut said = SpanSummed::default();
        said.read.unchanged = unchanged;
        said.read.inbox = inbox;
        said.read.desk_records = desk_records;
        said.read.reordered = reordered;
        assert_eq!(left_out(&said), None, "said in its place");
        nothing(&said).unwrap()
    };
    assert_eq!(
        of(2, 0, 0, 0),
        "No page says anything else than it did before."
    );
    assert_eq!(
        of(0, 3, 0, 0),
        "Nothing was read, because the changes on these days are all in the inbox."
    );
    assert_eq!(
        of(0, 1, 1, 1),
        "Nothing was read, because the changes on these days are all in the inbox, in the records \
         of your desk answers or in reorganisations of many pages at once."
    );
    assert_eq!(
        of(1, 1, 0, 0),
        "Nothing was read, because 1 page says what it said before, and the other changes on \
         these days are all in the inbox."
    );
}
