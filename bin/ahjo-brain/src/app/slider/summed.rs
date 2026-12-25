//! What the days chosen added up to: what stopped being true, and what is
//! new, as the user's own coding agent writes it once they ask.
//!
//! The agent works for as long as its answer is waited for: other days
//! chosen, or the timeline closed, end it. An answer is kept while the app
//! runs, with the days it is of, and shows for no others.

use super::*;
use ahjo_app_kit::link::server::off_while_held;
use ahjo_app_kit::widgets::merge::{Row as Words, Sign};
use ahjo_brain_contract::pages::{NO_AGENT, SpanSummed, Statement};

mod drawn;

/// An answer, and what it is of.
pub(in crate::app) struct Sum {
    brain: Brain,
    span: DaySpan,
    /// The commits of those days when it was asked for.
    commits: HashSet<String>,
    said: SpanSummed,
}

#[derive(Default)]
pub(super) enum Summing {
    #[default]
    Unasked,
    /// Dropping it ends the agent.
    Writes(#[allow(dead_code, reason = "held for its drop")] Task<()>),
    Failed(Error),
    /// In the list's place.
    Shown(Rc<Sum>),
}

/// The words that a statement rests on, for its page to open at.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Quote {
    pub words: String,
    /// They are of the page as the days began, and not as they ended.
    pub is_was: bool,
}

impl Sum {
    /// Its statements as they are listed, each with whether it is one that
    /// stopped being true.
    fn statements(&self) -> impl Iterator<Item = (&Statement, bool)> {
        let changed = self.said.changed.iter().flat_map(|it| {
            let now = it.now.iter().map(|now| (now, false));
            std::iter::once((&it.was, true)).chain(now)
        });
        changed.chain(self.said.new.iter().map(|new| (new, false)))
    }

    /// The pages in the sky that its statements are from, in their order.
    pub fn pages(&self, corpus: &Corpus) -> Vec<usize> {
        let mut pages = vec![];
        for page in self.statements().filter_map(|(it, _)| page_of(it, corpus)) {
            if !pages.contains(&page) {
                pages.push(page);
            }
        }
        pages
    }

    pub fn page(&self, nth: usize, corpus: &Corpus) -> Option<usize> {
        page_of(self.statements().nth(nth)?.0, corpus)
    }
}

fn page_of(statement: &Statement, corpus: &Corpus) -> Option<usize> {
    corpus
        .by_path(&statement.path)
        .filter(|_| statement.is_there)
}

/// What is said where there is no statement to show.
fn nothing(said: &SpanSummed) -> Option<&'static str> {
    if !(said.changed.is_empty() && said.new.is_empty()) {
        return None;
    }
    Some(match (said.unsupported.is_empty(), said.read.pages) {
        (false, _) => {
            "Something was written, but the pages do not bear any of it out, so it is not shown."
        }
        (true, 0) => "No page says anything else than it did before.",
        (true, _) => "Nothing that was true stopped being so, and nothing new stood out.",
    })
}

/// What an answer does not have, once for all of it.
fn left_out(said: &SpanSummed) -> Option<String> {
    let were = |n: usize| if n == 1 { "was" } else { "were" };
    let mut says = vec![];
    let (cut, left) = (said.read.cut.len(), said.read.left_out.len());
    match (cut, left) {
        (0, 0) => {}
        (cut, 0) => says.push(format!(
            "There was not room for all the changes: {} {} read only in part.",
            pages(cut),
            were(cut)
        )),
        (0, left) => says.push(format!(
            "There was not room for all the changes: {} {} not read.",
            pages(left),
            were(left)
        )),
        (cut, left) => says.push(format!(
            "There was not room for all the changes: {} {} read only in part, and {left} not at all.",
            pages(cut),
            were(cut)
        )),
    }
    match (said.read.desk_records, said.read.inbox) {
        (0, 0) => {}
        (0, _) => says.push("The inbox was not read.".into()),
        (_, 0) => says.push("The records of your desk answers were not read.".into()),
        _ => says.push("The records of your desk answers and the inbox were not read.".into()),
    }
    match said.unsupported.len() {
        // Said in their place.
        _ if nothing(said).is_some() => {}
        0 => {}
        1 => says.push("1 statement was left out: the pages do not bear it out.".into()),
        n => says.push(format!(
            "{n} statements were left out: the pages do not bear them out."
        )),
    }
    (!says.is_empty()).then(|| says.join(" "))
}

/// Why there is no answer. The server ends its words with the command that
/// needs no agent, which nobody types here.
fn why(error: &Error) -> String {
    let said = error.message.trim_end_matches('.');
    let said = [", or use brain days", ". brain days needs no agent"]
        .iter()
        .find_map(|end| said.strip_suffix(end))
        .unwrap_or(said);
    if error.code != NO_AGENT {
        return format!("This was not written: {said}.");
    }
    let mut letters = said.chars();
    let first = letters.next().map(|it| it.to_uppercase().to_string());
    format!("{}{}.", first.unwrap_or_default(), letters.as_str())
}

/// Where `rows` have the words of `quote`, by row: at the end of the days it
/// is of, and among what changed if they are there more than once. Only
/// letters and digits are held against each other, since a quote may leave
/// out a page's marks and break its lines elsewhere.
pub(super) fn find(rows: &[Words], quote: &Quote) -> Vec<(usize, std::ops::Range<usize>)> {
    let changed = if quote.is_was { Sign::Gone } else { Sign::Came };
    let mut letters: Vec<(char, usize, usize)> = vec![];
    for (at, row) in rows.iter().enumerate() {
        if row.sign == changed || row.sign == Sign::Plain {
            let words = row
                .text
                .char_indices()
                .filter(|(_, it)| it.is_alphanumeric());
            letters.extend(words.map(|(byte, letter)| (letter, at, byte)));
        }
    }
    let wanted: Vec<char> = (quote.words.chars())
        .filter(|it| it.is_alphanumeric())
        .collect();
    if wanted.is_empty() {
        return vec![];
    }
    let mut found = letters
        .windows(wanted.len())
        .filter(|there| there.iter().map(|it| it.0).eq(wanted.iter().copied()))
        .peekable();
    let first = found.peek().copied();
    let best = found.find(|there| there.iter().any(|it| rows[it.1].sign == changed));
    let mut words: Vec<(usize, std::ops::Range<usize>)> = vec![];
    for &(letter, row, byte) in best.or(first).into_iter().flatten() {
        let end = byte + letter.len_utf8();
        match words.last_mut() {
            Some((last, words)) if *last == row => words.end = end,
            _ => words.push((row, byte..end)),
        }
    }
    words
}

impl Slider {
    fn commits(&self) -> Option<HashSet<String>> {
        let told = self.told.as_ref()?.as_ref().ok()?;
        Some(told.commits.iter().map(|it| it.commit.clone()).collect())
    }

    pub(super) fn sum(&self) -> Option<&Rc<Sum>> {
        match &self.summing {
            Summing::Shown(sum) => Some(sum),
            _ => None,
        }
    }
}

impl BrainApp {
    /// The answer kept for the days chosen.
    fn sum_kept(&self) -> Option<&Rc<Sum>> {
        let span = self.slider()?.span();
        (self.sums.iter()).find(|it| it.span == span && it.brain == self.brain)
    }

    /// Shows what the days chosen added up to; asks for it where it is not
    /// known yet.
    fn see_sum(&mut self, cx: &mut Context<Self>) {
        match self.sum_kept().cloned() {
            Some(sum) => self.show_sum(sum, cx),
            None => self.ask_sum(cx),
        }
    }

    fn show_sum(&mut self, sum: Rc<Sum>, cx: &mut Context<Self>) {
        if let Some(slider) = self.slider_mut() {
            slider.summing = Summing::Shown(sum);
            slider.stated = Highlight::new();
            // The list that the hand was in is not there any more.
            slider.is_held = false;
            cx.notify();
        }
    }

    fn ask_sum(&mut self, cx: &mut Context<Self>) {
        let brain = self.brain.clone();
        let Some(slider) = self.slider_mut() else {
            return;
        };
        let Some(commits) = slider.commits() else {
            return;
        };
        let span = slider.span();
        let asked = {
            let (brain, span) = (brain.clone(), span.clone());
            cx.background_spawn(off_while_held(async move { brain.sum_up(span).await }))
        };
        slider.summing = Summing::Writes(cx.spawn(async move |me, cx| {
            let said = asked.await;
            let _ = me.update(cx, |me, cx| match said {
                Ok(said) => me.sum_came(
                    Sum {
                        brain,
                        span,
                        commits,
                        said,
                    },
                    cx,
                ),
                Err(error) => {
                    if let Some(slider) = me.slider_mut() {
                        slider.summing = Summing::Failed(error);
                        cx.notify();
                    }
                }
            });
        }));
        cx.notify();
    }

    fn sum_came(&mut self, sum: Sum, cx: &mut Context<Self>) {
        (self.sums).retain(|it| !(it.span == sum.span && it.brain == sum.brain));
        let sum = Rc::new(sum);
        self.sums.push(sum.clone());
        match self.slider_mut() {
            // A list in use stays; the words over it open the answer.
            Some(slider) if slider.is_held && slider.opened.is_none() => {
                slider.summing = Summing::Unasked;
                cx.notify();
            }
            _ => self.show_sum(sum, cx),
        }
    }

    /// Ends the writing, or goes from the answer back to the list.
    fn leave_sum(&mut self, cx: &mut Context<Self>) {
        if let Some(slider) = self.slider_mut() {
            slider.summing = Summing::Unasked;
            cx.notify();
        }
    }

    /// Opens the page of the `nth` statement at the words it rests on.
    fn open_statement(&mut self, nth: usize, cx: &mut Context<Self>) {
        let Some(slider) = self.slider_mut() else {
            return;
        };
        let Some(sum) = slider.sum().cloned() else {
            return;
        };
        let Some((statement, is_was)) = sum.statements().nth(nth) else {
            return;
        };
        slider.stated.point(nth);
        let key = Key {
            path: statement.path.clone(),
            nth: 0,
        };
        let quote = Quote {
            words: statement.quote.clone(),
            is_was,
        };
        self.open_changed(key, statement.title.clone(), Some(quote), cx);
    }

    /// A key while the answer is shown. Whether it took it.
    pub(super) fn sum_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(slider) = self.slider_mut() else {
            return false;
        };
        let Some(sum) = slider.sum() else {
            return false;
        };
        let order: Vec<usize> = (0..sum.statements().count()).collect();
        match slider.stated.key(&order, key) {
            Some(Keyed::Lit) => {}
            Some(Keyed::Took(nth)) => self.open_statement(nth, cx),
            None => {
                let scroll = slider.stated.scroll();
                let page = f32::from(scroll.bounds().size.height) * d::PAGE;
                match key {
                    "pagedown" => scrolled(scroll, page),
                    "pageup" => scrolled(scroll, -page),
                    "backspace" => self.leave_sum(cx),
                    "space" => self.play_pause(cx),
                    _ => return false,
                }
            }
        }
        cx.notify();
        true
    }

    /// Escape lets go of the answer, or of the writing. Whether there was
    /// any.
    pub(super) fn sum_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let is_there = (self.slider())
            .is_some_and(|it| matches!(it.summing, Summing::Writes(_) | Summing::Shown(_)));
        if is_there {
            self.leave_sum(cx);
        }
        is_there
    }
}

#[cfg(test)]
mod journey;
