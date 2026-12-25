//! What the days chosen added up to: what stopped being true, and what is
//! new, as the user's own coding agent writes it once they ask.
//!
//! The agent works for as long as its answer is waited for: other days
//! chosen, or the timeline closed, end it. An answer is kept while the app
//! runs, with the days it is of, and shows for no others.

use super::*;
use ahjo_app_kit::link::server::{MAYBE_SENT, off_while_held};
use ahjo_app_kit::widgets::merge::{Row as Words, Sign};
use ahjo_brain_contract::pages::{NO_AGENT, SpanRead, SpanSummed, Statement};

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

    /// Something was written, and none of it holds.
    fn is_unsupported(&self) -> bool {
        is_empty(&self.said) && !self.said.unsupported.is_empty()
    }
}

/// It has no statement to show.
fn is_empty(said: &SpanSummed) -> bool {
    said.changed.is_empty() && said.new.is_empty()
}

/// What is said where there is no statement to show.
fn nothing(said: &SpanSummed) -> Option<String> {
    if !is_empty(said) {
        return None;
    }
    let read = &said.read;
    let words = match (said.unsupported.is_empty(), read.pages) {
        (false, _) => {
            "An answer was written, but the pages do not support any of it, so it is not shown."
        }
        (true, 0) => return Some(not_read(read)),
        (true, _) => "Nothing that was true stopped being so, and nothing new stood out.",
    };
    Some(words.to_owned())
}

/// Why no page was read.
fn not_read(read: &SpanRead) -> String {
    // There was no room, which is said with what is left out.
    if !read.left_out.is_empty() {
        return "Nothing was read.".to_owned();
    }
    let places = [
        (read.inbox, "in the inbox"),
        (read.desk_records, "in the records of your desk answers"),
        (read.reordered, "in reorganisations of many pages at once"),
    ];
    let places: Vec<&str> = (places.iter())
        .filter(|(n, _)| *n > 0)
        .map(|(_, place)| *place)
        .collect();
    let places = match places.as_slice() {
        [] => return "No page says anything else than it did before.".to_owned(),
        [one] => (*one).to_owned(),
        [others @ .., last] => format!("{} or {last}", others.join(", ")),
    };
    let same = match read.unchanged {
        0 => {
            return format!(
                "Nothing was read, because the changes on these days are all {places}."
            );
        }
        1 => "1 page says what it said before".to_owned(),
        n => format!("{n} pages say what they said before"),
    };
    format!(
        "Nothing was read, because {same}, and the other changes on these days are all {places}."
    )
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
    let is_read = said.read.pages > 0;
    match (said.read.desk_records, said.read.inbox) {
        // With nothing read, they are said to be why.
        _ if !is_read => {}
        (0, 0) => {}
        (0, _) => says.push("The inbox was not read.".into()),
        (_, 0) => says.push("The records of your desk answers were not read.".into()),
        _ => says.push("The records of your desk answers and the inbox were not read.".into()),
    }
    match said.read.reordered {
        _ if !is_read => {}
        0 => {}
        1 => says.push("1 reorganisation of many pages at once was not read.".into()),
        n => says.push(format!(
            "{n} reorganisations of many pages at once were not read."
        )),
    }
    match said.unsupported.len() {
        // Said in their place.
        _ if nothing(said).is_some() => {}
        0 => {}
        1 => says.push("1 statement was left out: the pages do not support it.".into()),
        n => says.push(format!(
            "{n} statements were left out: the pages do not support them."
        )),
    }
    (!says.is_empty()).then(|| says.join(" "))
}

/// Why there is no answer. The server ends its words with the command that
/// needs no agent, which nobody types here, and names the section of its
/// file in brackets.
fn why(error: &Error) -> String {
    // Its own words are of a page that was being saved.
    if error.code == MAYBE_SENT {
        return "The connection to the brain was lost before an answer came.".to_owned();
    }
    let said = error.message.trim_end_matches('.');
    let said = [", or use brain days", ". brain days needs no agent"]
        .iter()
        .find_map(|end| said.strip_suffix(end))
        .unwrap_or(said);
    if error.code != NO_AGENT {
        return format!("This was not written: {said}.");
    }
    let said = said.replace(" ([brain.ask])", "");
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

    /// Which page of these days `it` is of, and whether that one is gone. Of
    /// several that had its path, it is the one with its title.
    fn page_said(&self, it: &Statement) -> (Key, bool) {
        let rows = self.list.pages.iter().chain(&self.list.desk);
        let row = rows
            .filter(|row| row.key.path == it.path)
            .min_by_key(|row| {
                (
                    row.title != it.title,
                    row.is_deleted == it.is_there,
                    row.key.nth,
                )
            });
        match row {
            Some(row) => (row.key.clone(), row.is_deleted || !it.is_there),
            None => {
                let path = it.path.clone();
                (Key { path, nth: 0 }, !it.is_there)
            }
        }
    }

    /// The page of a statement in the sky; none when it is gone.
    fn page_in_sky(&self, it: &Statement, corpus: &Corpus) -> Option<usize> {
        let (key, is_gone) = self.page_said(it);
        key.page(corpus).filter(|_| !is_gone)
    }

    /// The pages in the sky that the statements of `sum` are from, in their
    /// order.
    pub(super) fn pages_of(&self, sum: &Sum, corpus: &Corpus) -> Vec<usize> {
        let mut pages = vec![];
        for (it, _) in sum.statements() {
            if let Some(page) = self.page_in_sky(it, corpus)
                && !pages.contains(&page)
            {
                pages.push(page);
            }
        }
        pages
    }

    /// The page of the statement pointed at or stood on.
    pub(super) fn page_stated(&self, sum: &Sum, corpus: &Corpus) -> Option<usize> {
        let (it, _) = sum.statements().nth(*self.stated.lit()?)?;
        self.page_in_sky(it, corpus)
    }

    /// Pages have changed on these days since `sum` was asked for.
    fn is_outdated(&self, sum: &Sum) -> bool {
        self.commits().is_some_and(|now| now != sum.commits)
    }

    /// Whether something over the list, or in the answer, asks the agent.
    fn has_question(&self) -> bool {
        match &self.summing {
            Summing::Writes(_) => false,
            Summing::Shown(sum) => sum.is_unsupported() || self.is_outdated(sum),
            _ => !self.list.pages.is_empty() && matches!(self.told, Some(Ok(_))),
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
            slider.is_on_question = false;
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
        // One is at it already.
        if matches!(slider.summing, Summing::Writes(_)) {
            return;
        }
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
            slider.is_on_question = false;
            cx.notify();
        }
    }

    /// Up from the first row, a key stands on the question over the list, or
    /// on what asks again in an answer, and Enter asks it. Whether the key was
    /// for that.
    pub(super) fn question_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(slider) = self.slider_mut() else {
            return false;
        };
        let is_first = match slider.sum() {
            Some(sum) => sum.statements().next().is_none() || slider.stated.lit() == Some(&0),
            None => {
                let first = slider.rows().next().map(|row| &row.key);
                first.is_some() && slider.lit.lit() == first
            }
        };
        match key {
            "up" if slider.is_on_question => {}
            "up" if is_first && slider.has_question() => {
                slider.is_on_question = true;
                slider.lit.set(None);
                slider.stated.set(None);
                // What asks again stands over the statements: in view, as
                // Enter spends tokens there.
                scrolled(slider.stated.scroll(), f32::MIN);
                // The hand has left the rows, so the answer may take their
                // place.
                self.left_list(cx);
            }
            "enter" if slider.is_on_question && slider.has_question() => match slider.summing {
                Summing::Unasked => self.see_sum(cx),
                _ => self.ask_sum(cx),
            },
            "down" | "home" | "end" => {
                slider.is_on_question = false;
                return false;
            }
            _ => return false,
        }
        cx.notify();
        true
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
        let (key, _) = slider.page_said(statement);
        slider.stated.point(nth);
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
