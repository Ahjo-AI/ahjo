//! What the browser's page works out by itself: how a document is marked and
//! compared, how a grilling round reads, and that nothing newer is undone.
//! Its own script runs here up to where it starts in a page.
#![cfg(unix)]

use rquickjs::{CatchResultExt, Context, Promise, Runtime};

const SCRIPT: &str = include_str!("../web/app.js");
const START: &str = "// ---- Startup ----";
const PAGE: &str = include_str!("page/page.js");

fn check(test: &str) {
    let (script, _) = SCRIPT.split_once(START).unwrap();
    let runtime = Runtime::new().unwrap();
    let context = Context::full(&runtime).unwrap();
    context.with(|js| {
        let all = format!("{PAGE}\n{script}\n(async () => {{ {test} }})()");
        let run = || js.eval::<Promise, _>(all)?.finish::<()>();
        if let Err(error) = run().catch(&js) {
            panic!("{error}");
        }
    });
}

macro_rules! pages {
    ($($name:ident),* $(,)?) => {$(
        #[test]
        fn $name() {
            check(include_str!(concat!("page/", stringify!($name), ".js")));
        }
    )*};
}

pages!(
    rounds_stay_apart_and_a_new_one_keeps_the_draft,
    a_documents_runs_are_its_own_text,
    a_grilling_round_offers_what_fits,
    a_jobs_check_says_why_it_failed,
    marks_are_saved_for_the_round_they_were_made_on,
    an_answer_given_in_a_chat_says_so,
    an_answer_nobody_was_told_says_so,
    what_comes_late_undoes_nothing,
    a_stored_answer_waits_until_it_is_sent,
    what_was_marked_and_not_sent_outlives_its_round,
    one_press_answers_one_ask_and_can_be_undone,
);
