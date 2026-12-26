//! An unsaved edit and somebody else's change to the same text, put together
//! line by line: what only one side changed is taken, and where both changed
//! the same lines the user picks.
use crate::widgets::undo::{Put, same_ends};
use similar::{Algorithm, DiffOp, TextDiff, capture_diff_slices_deadline};
use std::ops::Range;
use std::time::{Duration, Instant};

/// The longest a comparison looks for the smallest difference; past it the
/// difference is still right, only larger.
const PATIENCE: Duration = Duration::from_millis(200);
/// A line still resembles the one it was with this share of it the same.
const RESEMBLES: f32 = 0.5;
/// Lines both sides changed are taken one by one only in blocks up to this.
const ONE_BY_ONE: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Mine,
    Theirs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// As it was, or changed the same way on both sides.
    Kept,
    /// Changed by the edit alone.
    Mine,
    /// Changed by somebody else alone.
    Theirs,
    /// Changed by both, differently: the user picks.
    Both,
}

/// Lines that belong together: where they are in the text both began from,
/// in the edit and in theirs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub kind: Kind,
    was: Range<usize>,
    mine: Range<usize>,
    theirs: Range<usize>,
    /// The side taken where both changed it.
    pub pick: Option<Side>,
}

/// Each line with its ending, so that joined they are the text again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Merge {
    was: Vec<String>,
    mine: Vec<String>,
    theirs: Vec<String>,
    pub pieces: Vec<Piece>,
}

/// A line of the text as the view shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub sign: Sign,
    /// Its number in the text put together; a line taken out has none.
    pub number: Option<usize>,
    pub text: String,
    pub piece: usize,
    /// The line of the edit it is or stands at (from 0).
    pub mine: Option<usize>,
    /// The first line of a side to pick.
    pub offers: Option<Side>,
    /// The words of `text` that differ from the line it was, or that it
    /// became, where the lines can be paired.
    pub changed: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    /// Of the text put together, the edit's own lines among them.
    Plain,
    /// Put in by them.
    Came,
    /// Taken out by them.
    Gone,
    /// The side not picked.
    Left,
    /// The side it stands for has no lines here.
    Nothing(Side),
}

fn lines(text: &str) -> Vec<String> {
    text.split_inclusive('\n').map(str::to_owned).collect()
}

/// A line without its ending.
fn words(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

/// Where `new` differs from `old`: the lines there, and those in their place.
fn changes(old: &[String], new: &[String]) -> Vec<(Range<usize>, Range<usize>)> {
    let until = Instant::now() + PATIENCE;
    let mut out: Vec<(Range<usize>, Range<usize>)> = vec![];
    for op in capture_diff_slices_deadline(Algorithm::Myers, old, new, Some(until)) {
        if matches!(op, DiffOp::Equal { .. }) {
            continue;
        }
        let (o, n) = (op.old_range(), op.new_range());
        match out.last_mut() {
            Some(last) if last.0.end == o.start && last.1.end == n.start => {
                last.0.end = o.end;
                last.1.end = n.end;
            }
            _ => out.push((o, n)),
        }
    }
    out
}

/// What makes `now` of `was`: line by line, and in a line from the first
/// letter that differs to the last.
pub fn line_puts(was: &str, now: &str) -> Vec<Put> {
    let (old, new) = (lines(was), lines(now));
    let (mut o, mut n) = (Ends::of(&old), Ends::of(&new));
    let puts = changes(&old, &new).into_iter().map(|(at, with)| {
        let (at, with) = (o.bytes(at), &now[n.bytes(with)]);
        let (head, tail) = same_ends(&was[at.clone()], with);
        let with = with[head..with.len() - tail].to_string();
        (at.start + head..at.end - tail, with)
    });
    puts.collect()
}

/// Past this many bytes a changed stretch is not compared word by word.
const WORD_BY_WORD: usize = 10_000;

/// What makes `now` of `was`, as [`line_puts`] has it, and in each stretch
/// word by word.
pub(crate) fn word_puts(was: &str, now: &str) -> Vec<Put> {
    let mut out = vec![];
    for (at, with) in line_puts(was, now) {
        let is_long = at.len().max(with.len()) > WORD_BY_WORD;
        if at.is_empty() || with.is_empty() || is_long {
            out.push((at, with));
            continue;
        }
        let (old, new) = (tokens(&was[at.clone()]), tokens(&with));
        let (mut o, mut n) = (Ends::of(&old), Ends::of(&new));
        out.extend(changes(&old, &new).into_iter().map(|(gone, come)| {
            let gone = o.bytes(gone);
            let gone = at.start + gone.start..at.start + gone.end;
            (gone, with[n.bytes(come)].to_owned())
        }));
    }
    out
}

/// Each word of `text`, and each letter between two.
fn tokens(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut is_in_word = false;
    for c in text.chars() {
        let is_word = c.is_alphanumeric();
        match out.last_mut().filter(|_| is_word && is_in_word) {
            Some(word) => word.push(c),
            None => out.push(c.to_string()),
        }
        is_in_word = is_word;
    }
    out
}

/// Where lines end in their text, asked from its first line on.
struct Ends<'a> {
    lines: &'a [String],
    line: usize,
    byte: usize,
}

impl Ends<'_> {
    fn of(lines: &[String]) -> Ends<'_> {
        Ends {
            lines,
            line: 0,
            byte: 0,
        }
    }

    fn byte(&mut self, line: usize) -> usize {
        let on = &self.lines[self.line..line];
        self.byte += on.iter().map(String::len).sum::<usize>();
        self.line = line;
        self.byte
    }

    fn bytes(&mut self, lines: Range<usize>) -> Range<usize> {
        self.byte(lines.start)..self.byte(lines.end)
    }
}

/// The lines a side has for `was`, given its changes there.
fn side_of(
    was: &Range<usize>,
    changes: &[(Range<usize>, Range<usize>)],
    kept: usize,
) -> Range<usize> {
    match (changes.first(), changes.last()) {
        (Some(first), Some(last)) => {
            first.1.start - (first.0.start - was.start)..last.1.end + (was.end - last.0.end)
        }
        // Nothing changed: as many lines, from where the side stands.
        _ => kept..kept + was.len(),
    }
}

fn resembles(line: &str, was: &str, until: Instant) -> bool {
    let (line, was) = (words(line).trim(), words(was).trim());
    let close = || {
        let compared = TextDiff::configure().deadline(until).diff_chars(was, line);
        compared.ratio() >= RESEMBLES
    };
    line == was || Instant::now() < until && close()
}

/// Whether half of the words in the two lines are in both.
fn has_half_of(one: &str, other: &str) -> bool {
    let words = |line| -> Vec<String> {
        let mut words = tokens(line);
        words.retain(|word| word.contains(char::is_alphanumeric));
        words
    };
    let (one, mut other) = (words(one), words(other));
    let all = one.len() + other.len();
    let mut both = 0;
    for word in one {
        if let Some(at) = other.iter().position(|it| *it == word) {
            other.swap_remove(at);
            both += 2;
        }
    }
    both > 0 && 2 * both >= all
}

/// What of `now` is not in `was`: from the first word they differ in to
/// the last.
fn difference(was: &str, now: &str) -> Range<usize> {
    let ahead = was
        .chars()
        .zip(now.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum::<usize>();
    let behind = was[ahead..]
        .chars()
        .rev()
        .zip(now[ahead..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum::<usize>();
    let start = now[..ahead]
        .rfind(char::is_whitespace)
        .map_or(0, |i| i + now[i..].chars().next().map_or(0, char::len_utf8));
    let end = now.len() - behind;
    // To the end of a word cut in two, and no space after a whole one.
    let whole = now[..end].trim_end();
    let end = if whole.len() < end {
        whole.len().max(start)
    } else {
        now[end..]
            .find(char::is_whitespace)
            .map_or(now.len(), |i| end + i)
    };
    start.min(end)..end
}

impl Merge {
    pub fn of(was: &str, mine: &str, theirs: &str) -> Self {
        let (was, mine, theirs) = (lines(was), lines(mine), lines(theirs));
        let (ours, others) = (changes(&was, &mine), changes(&was, &theirs));
        let mut out = Merge {
            was,
            mine,
            theirs,
            pieces: vec![],
        };
        let (mut i, mut j) = (0, 0);
        // The next line of each text not yet in a piece.
        let (mut at, mut m, mut t) = (0, 0, 0);
        while i < ours.len() || j < others.len() {
            let start = match (ours.get(i), others.get(j)) {
                (Some(a), Some(b)) => a.0.start.min(b.0.start),
                (Some(a), None) => a.0.start,
                (_, Some(b)) => b.0.start,
                (None, None) => break,
            };
            out.piece(at..start, m..m + (start - at), t..t + (start - at));
            m += start - at;
            t += start - at;
            // Changes that overlap are one; so is one put in right at
            // another's edge, whose order nobody can tell.
            let (from_i, from_j) = (i, j);
            let mut was = start..start;
            let joins = |was: &Range<usize>, first: bool, c: &Range<usize>| {
                c.start < was.end || c.start == was.end && (first || c.is_empty() || was.is_empty())
            };
            loop {
                let first = i == from_i && j == from_j;
                if let Some(c) = ours.get(i).filter(|c| joins(&was, first, &c.0)) {
                    was.end = was.end.max(c.0.end);
                    i += 1;
                } else if let Some(c) = others.get(j).filter(|c| joins(&was, first, &c.0)) {
                    was.end = was.end.max(c.0.end);
                    j += 1;
                } else {
                    break;
                }
            }
            let mine = side_of(&was, &ours[from_i..i], m);
            let theirs = side_of(&was, &others[from_j..j], t);
            (at, m, t) = (was.end, mine.end, theirs.end);
            out.changed(was, mine, theirs);
        }
        let end = out.was.len();
        let (mine, theirs) = (m..out.mine.len(), t..out.theirs.len());
        out.piece(at..end, mine, theirs);
        out.ask_of_keys();
        out
    }

    /// The two where nobody knows the text both began from: a line that only
    /// one of them has stays, and where each has its own the user picks. So
    /// it is where each has the same line a little changed, and the two were
    /// lined up past one another.
    pub fn of_two(mine: &str, theirs: &str) -> Self {
        let (ours, others) = (lines(mine), lines(theirs));
        let (mut both, mut at) = (String::new(), 0);
        for (gone, _) in changes(&ours, &others) {
            both.extend(ours[at..gone.start].iter().map(String::as_str));
            at = gone.end;
        }
        both.extend(ours[at..].iter().map(String::as_str));
        let mut out = Self::of(&both, mine, theirs);
        while let Some(at) = out.line_twice() {
            out.is_one(at, at + 2);
        }
        out
    }

    /// Makes the pieces from `first` to `last` one place to pick.
    fn is_one(&mut self, first: usize, last: usize) {
        let (a, z) = (&self.pieces[first], &self.pieces[last]);
        let one = Piece {
            kind: Kind::Both,
            was: a.was.start..z.was.end,
            mine: a.mine.start..z.mine.end,
            theirs: a.theirs.start..z.theirs.end,
            pick: None,
        };
        self.pieces.splice(first..=last, [one]);
    }

    /// The first of three pieces of which the outer two have, one in the edit
    /// and one in theirs, a line with half of the other's words.
    fn line_twice(&self) -> Option<usize> {
        let mine = |p: &Piece| match p.kind {
            Kind::Mine | Kind::Both => &self.mine[p.mine.clone()],
            _ => &[],
        };
        let theirs = |p: &Piece| match p.kind {
            Kind::Theirs | Kind::Both => &self.theirs[p.theirs.clone()],
            _ => &[],
        };
        let is_twice = |mine: &[String], theirs: &[String]| {
            (mine.iter()).any(|line| theirs.iter().any(|other| has_half_of(line, other)))
        };
        self.pieces.windows(3).position(|p| {
            is_twice(mine(&p[0]), theirs(&p[2])) || is_twice(mine(&p[2]), theirs(&p[0]))
        })
    }

    /// A key that both added to the header, each in a place of its own, is
    /// one place to pick: with both lines the header would have it twice.
    fn ask_of_keys(&mut self) {
        // Its lines are above the words, which begin past its last line.
        let is_mark = |line: &String| words(line) == "---";
        if !self.was.first().is_some_and(is_mark) {
            return;
        }
        let Some(end) = self.was.iter().skip(1).position(is_mark) else {
            return;
        };
        while let Some((a, z)) = self.key_twice(end + 1) {
            self.is_one(a, z);
        }
    }

    /// The first and the last of the pieces between two that add the same
    /// key above line `end`, one in the edit and one in theirs.
    fn key_twice(&self, end: usize) -> Option<(usize, usize)> {
        let key = |line: &String| {
            let (key, _) = line.split_once(':')?;
            (!key.is_empty() && !key.starts_with([' ', '\t', '#', '-'])).then(|| key.to_owned())
        };
        let added = |piece: &Piece, lines: &[String]| {
            let was: Vec<_> = self.was[piece.was.clone()].iter().filter_map(key).collect();
            let mut keys: Vec<_> = lines.iter().filter_map(key).collect();
            keys.retain(|key| !was.contains(key));
            keys
        };
        let of = |side: Side| {
            let pieces = self.pieces.iter().enumerate();
            let head = pieces.take_while(move |(_, p)| p.was.end <= end);
            head.filter(move |(_, p)| match side {
                Side::Mine => matches!(p.kind, Kind::Mine | Kind::Both),
                Side::Theirs => matches!(p.kind, Kind::Theirs | Kind::Both),
            })
        };
        for (m, mine) in of(Side::Mine) {
            let keys = added(mine, &self.mine[mine.mine.clone()]);
            for (t, theirs) in of(Side::Theirs).filter(|(t, _)| *t != m) {
                let others = added(theirs, &self.theirs[theirs.theirs.clone()]);
                if others.iter().any(|key| keys.contains(key)) {
                    return Some((m.min(t), m.max(t)));
                }
            }
        }
        None
    }

    /// Lines changed somewhere: one by one where each is still plainly the
    /// line it was, else as one.
    fn changed(&mut self, was: Range<usize>, mine: Range<usize>, theirs: Range<usize>) {
        let n = was.len();
        let until = Instant::now() + PATIENCE;
        let paired = n > 1
            && n <= ONE_BY_ONE
            && self.kind(&was, &mine, &theirs) == Kind::Both
            && mine.len() == n
            && theirs.len() == n
            && (0..n).all(|k| {
                let line = &self.was[was.start + k];
                resembles(&self.mine[mine.start + k], line, until)
                    && resembles(&self.theirs[theirs.start + k], line, until)
            });
        if !paired {
            return self.piece(was, mine, theirs);
        }
        for k in 0..n {
            let one = |r: &Range<usize>| r.start + k..r.start + k + 1;
            self.piece(one(&was), one(&mine), one(&theirs));
        }
    }

    fn kind(&self, was: &Range<usize>, mine: &Range<usize>, theirs: &Range<usize>) -> Kind {
        let (was, mine, theirs) = (
            &self.was[was.clone()],
            &self.mine[mine.clone()],
            &self.theirs[theirs.clone()],
        );
        if mine == theirs {
            Kind::Kept
        } else if theirs == was {
            Kind::Mine
        } else if mine == was {
            Kind::Theirs
        } else {
            Kind::Both
        }
    }

    fn piece(&mut self, was: Range<usize>, mine: Range<usize>, theirs: Range<usize>) {
        if was.is_empty() && mine.is_empty() && theirs.is_empty() {
            return;
        }
        self.pieces.push(Piece {
            kind: self.kind(&was, &mine, &theirs),
            was,
            mine,
            theirs,
            pick: None,
        });
    }

    /// The lines `piece` puts in the text, where that is settled.
    fn taken(&self, piece: &Piece) -> Option<&[String]> {
        let theirs = match piece.kind {
            Kind::Kept | Kind::Mine => false,
            Kind::Theirs => true,
            Kind::Both => piece.pick? == Side::Theirs,
        };
        Some(if theirs {
            &self.theirs[piece.theirs.clone()]
        } else {
            &self.mine[piece.mine.clone()]
        })
    }

    /// The text with both changes, once each place both changed is picked.
    pub fn text(&self) -> Option<String> {
        let mut out = String::new();
        for piece in &self.pieces {
            out.extend(self.taken(piece)?.iter().map(String::as_str));
        }
        Some(out)
    }

    /// The text with both changes, and of what both changed the lines of
    /// `side`.
    pub fn text_with(mut self, side: Side) -> String {
        for piece in &mut self.pieces {
            piece.pick = Some(side);
        }
        self.text().unwrap_or_default()
    }

    pub fn is_settled(&self) -> bool {
        self.pieces
            .iter()
            .all(|p| p.kind != Kind::Both || p.pick.is_some())
    }

    /// Their text it was worked out from.
    pub fn theirs(&self) -> String {
        self.theirs.concat()
    }

    /// The edit it was worked out from.
    pub fn mine(&self) -> String {
        self.mine.concat()
    }

    /// Whether it puts the same things together, whatever was picked.
    pub fn same(&self, other: &Merge) -> bool {
        self.was == other.was && self.mine == other.mine && self.theirs == other.theirs
    }

    /// Where byte `at` of the edit is in the text put together.
    pub fn moved(&self, at: usize) -> usize {
        let size = |lines: &[String]| lines.iter().map(String::len).sum::<usize>();
        let (mut before, mut after) = (0, 0);
        for piece in &self.pieces {
            let mine = &self.mine[piece.mine.clone()];
            let taken = self.taken(piece).unwrap_or(mine);
            if at < before + size(mine) {
                return after + if taken == mine { at - before } else { 0 };
            }
            before += size(mine);
            after += size(taken);
        }
        after
    }

    /// How many lines somebody else changed, and how many of them the edit
    /// changed too.
    pub fn changed_lines(&self) -> (usize, usize) {
        let said = |lines: &[String]| lines.iter().filter(|l| !l.trim().is_empty()).count();
        let (mut all, mut both) = (0, 0);
        for p in &self.pieces {
            if !matches!(p.kind, Kind::Theirs | Kind::Both) {
                continue;
            }
            // A place picked as one may hold lines that did not change.
            let (before, after) = (&self.was[p.was.clone()], &self.theirs[p.theirs.clone()]);
            let n: usize = changes(before, after)
                .iter()
                .map(|(was, theirs)| {
                    let (was, now) = (&before[was.clone()], &after[theirs.clone()]);
                    // A blank line between paragraphs is not one to a reader.
                    said(was).max(said(now)).max(1)
                })
                .sum();
            all += n;
            if p.kind == Kind::Both {
                both += n;
            }
        }
        (all, both)
    }

    /// In a line: what changed, and whether the edit changed it too.
    /// `place` is where it changed, as " on disk"; or nothing, where it is
    /// a person's or an agent's doing and is said to be.
    pub fn says(&self, place: &str) -> String {
        let count = |n: usize| if n == 1 { "line" } else { "lines" };
        let (all, both) = self.changed_lines();
        if place.is_empty() {
            return match (all, both) {
                (0, _) => "What somebody else changed is in your text already.".into(),
                (n, 0) => format!("Somebody else changed {n} other {}.", count(n)),
                (1, _) => "Somebody else changed 1 line that you changed too.".into(),
                (n, b) if n == b => {
                    format!("Somebody else changed {n} lines that you changed too.")
                }
                (n, b) => format!("Somebody else changed {n} lines, {b} of them yours too."),
            };
        }
        match (all, both) {
            (0, _) => format!("What changed{place} is in your edit already."),
            (n, 0) => format!("{n} other {} changed{place}.", count(n)),
            (1, _) => format!("1 line changed{place}, and you changed it too."),
            (n, b) if n == b => format!("{n} lines changed{place}, and you changed them too."),
            (n, 1) => format!("{n} lines changed{place}, one of them yours too."),
            (n, b) => format!("{n} lines changed{place}, {b} of them yours too."),
        }
    }

    /// The whole text as the view shows it.
    pub fn rows(&self) -> Vec<Row> {
        let mut out = vec![];
        let mut next = 1;
        for (piece, p) in self.pieces.iter().enumerate() {
            let mut put =
                |sign: Sign, lines: &[String], from: Option<usize>, side: Option<Side>| {
                    // The lines these are held against, one for one.
                    let beside = match (p.kind, sign) {
                        (Kind::Theirs, Sign::Gone) => &self.theirs[p.theirs.clone()],
                        (Kind::Theirs | Kind::Both, _) => &self.was[p.was.clone()],
                        _ => &[],
                    };
                    let beside = Some(beside).filter(|b| b.len() == lines.len());
                    for (k, line) in lines.iter().enumerate() {
                        let text = words(line);
                        let changed = beside.map_or(0..0, |b| difference(words(&b[k]), text));
                        out.push(Row {
                            sign,
                            number: from.map(|n| n + k),
                            text: text.to_owned(),
                            piece,
                            mine: (sign != Sign::Came && side != Some(Side::Theirs))
                                .then_some(p.mine.start + k),
                            offers: side.filter(|_| k == 0),
                            changed,
                        });
                    }
                    if let Some(side) = side.filter(|_| lines.is_empty()) {
                        out.push(Row {
                            sign: Sign::Nothing(side),
                            number: None,
                            text: String::new(),
                            piece,
                            mine: None,
                            offers: Some(side),
                            changed: 0..0,
                        });
                    }
                };
            let mine = &self.mine[p.mine.clone()];
            let theirs = &self.theirs[p.theirs.clone()];
            match p.kind {
                Kind::Kept | Kind::Mine => put(Sign::Plain, mine, Some(next), None),
                Kind::Theirs => {
                    put(Sign::Gone, &self.was[p.was.clone()], None, None);
                    put(Sign::Came, theirs, Some(next), None);
                }
                Kind::Both => {
                    let left = |side| p.pick.is_some_and(|pick| pick != side);
                    let shown = |side, sign| match left(side) {
                        true => (Sign::Left, None),
                        false => (sign, Some(next)),
                    };
                    let (sign, from) = shown(Side::Theirs, Sign::Came);
                    put(sign, theirs, from, Some(Side::Theirs));
                    let (sign, from) = shown(Side::Mine, Sign::Plain);
                    put(sign, mine, from, Some(Side::Mine));
                }
            }
            next += self.taken(p).unwrap_or(mine).len();
        }
        out
    }

    /// The first row of each place to look at: a change of theirs that is not
    /// in the edit already.
    pub fn stops(&self, rows: &[Row]) -> Vec<usize> {
        let mut last = None;
        let mut out = vec![];
        for (i, row) in rows.iter().enumerate() {
            let kind = self.pieces[row.piece].kind;
            if matches!(kind, Kind::Theirs | Kind::Both) && last != Some(row.piece) {
                out.push(i);
            }
            last = Some(row.piece);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(m: &Merge) -> Vec<Kind> {
        m.pieces.iter().map(|p| p.kind).collect()
    }

    fn picked(m: Merge, side: Side) -> String {
        m.text_with(side)
    }

    #[test]
    fn of_two_texts_alone_nothing_is_taken_out() {
        let m = Merge::of_two("a\n-\nmine\n-\nc\n", "a\n-\nb\n-\nc\n-\nnew\n");
        assert_eq!(
            kinds(&m),
            [Kind::Kept, Kind::Both, Kind::Kept, Kind::Theirs]
        );
        // A line only one of them has stays, whoever wrote or took it out.
        let m = Merge::of_two("a\nmine\nb\n", "a\nb\ntheirs\n");
        assert_eq!(m.text().as_deref(), Some("a\nmine\nb\ntheirs\n"));
        // The same line a little changed is picked, not there twice, also
        // where only the blank line beside it was lined up.
        let m = Merge::of_two("a\n\nThree here.\n", "a\nThree here, too.\n\n");
        assert_eq!(m.text(), None);
        assert_eq!(picked(m, Side::Theirs), "a\nThree here, too.\n\n");
    }

    #[test]
    fn changes_to_different_lines_are_both_kept() {
        let m = Merge::of("a\nb\nc\nd\n", "a\nb\nmine\nd\n", "theirs\nb\nc\nd\nnew\n");
        assert_eq!(m.text().as_deref(), Some("theirs\nb\nmine\nd\nnew\n"));
        assert_eq!(m.says(" on disk"), "2 other lines changed on disk.");
        // Touching but not overlapping: still two changes.
        let m = Merge::of("a\nb\nc\n", "a\nmine\nc\n", "theirs\nb\nc\n");
        assert_eq!(m.text().as_deref(), Some("theirs\nmine\nc\n"));
        assert_eq!(m.says(" on disk"), "1 other line changed on disk.");
        // Line endings and a last line without one stay as they are.
        let m = Merge::of("a\r\nb\r\nc", "a\r\nb\r\nmine", "theirs\r\nb\r\nc");
        assert_eq!(m.text().as_deref(), Some("theirs\r\nb\r\nmine"));
    }

    /// A person's page says who changed it, and counts no blank lines.
    #[test]
    fn a_page_says_that_somebody_else_changed_it() {
        let says = |mine: &str, theirs: &str| Merge::of("a\nb\nc\n", mine, theirs).says("");
        assert_eq!(
            says("a\nb\nmine\n", "a\n\nnew\nb\nc\n"),
            "Somebody else changed 1 other line."
        );
        assert_eq!(
            says("a\nb\nmine\n", "a\nb\ntheirs\n"),
            "Somebody else changed 1 line that you changed too."
        );
        assert_eq!(
            says("a\nb\nmine\n", "x\nb\ntheirs\n"),
            "Somebody else changed 2 lines, 1 of them yours too."
        );
    }

    #[test]
    fn a_text_is_made_of_another_line_by_line() {
        for (was, now, puts) in [
            ("a\nb\nc\n", "a\nnew\nb\nc d\n", 2),
            ("a\r\nb", "é\r\nb\r\n", 1),
            ("", "a\n", 1),
            ("a\n", "", 1),
        ] {
            let made = line_puts(was, now);
            assert_eq!(made.len(), puts, "{made:?}");
            assert_eq!(crate::widgets::undo::with_puts(was, &made), now);
        }
        assert_eq!(line_puts("one two\n", "one 2 two\n"), [(4..4, "2 ".into())]);
        let (was, now) = ("a b, c.\n", "a x, c d.\nnew\n");
        let puts = [(2..3, "x"), (6..6, " d"), (7..7, "\nnew")];
        assert_eq!(
            word_puts(was, now),
            puts.map(|(at, with)| (at, with.into()))
        );
    }

    #[test]
    fn the_same_line_is_picked() {
        let was = "one = 3;\ntwo = 22;\nx\nlast\n";
        let m = Merge::of(
            was,
            "one = 4;\ntwo = 22;\nx\nlast\n",
            "one = 5;\ntwo = 23;\nx\nlast\n",
        );
        // Each line on its own: only the first is changed by both.
        assert_eq!(kinds(&m), [Kind::Both, Kind::Theirs, Kind::Kept]);
        assert_eq!(
            m.says(" on disk"),
            "2 lines changed on disk, one of them yours too."
        );
        assert_eq!(m.text(), None);
        assert_eq!(
            picked(m.clone(), Side::Mine),
            "one = 4;\ntwo = 23;\nx\nlast\n"
        );
        assert_eq!(picked(m, Side::Theirs), "one = 5;\ntwo = 23;\nx\nlast\n");
    }

    #[test]
    fn lines_that_are_not_the_ones_they_were_are_picked_as_one() {
        let m = Merge::of("a\nb\nc\n", "n\na2\nb2\n", "a3\nb\nc\n");
        assert_eq!(kinds(&m), [Kind::Both]);
        assert_eq!(
            m.says(" on disk"),
            "1 line changed on disk, and you changed it too."
        );
        assert_eq!(picked(m.clone(), Side::Theirs), "a3\nb\nc\n");
        assert_eq!(picked(m, Side::Mine), "n\na2\nb2\n");
    }

    #[test]
    fn two_put_in_at_one_place_are_picked() {
        let m = Merge::of("a\nb\n", "a\nmine\nb\n", "a\ntheirs\nb\n");
        assert_eq!(kinds(&m), [Kind::Kept, Kind::Both, Kind::Kept]);
        let m = Merge::of("a\nb\n", "a\nb\nmine\n", "a\n");
        assert_eq!(kinds(&m), [Kind::Kept, Kind::Both]);
        let rows = m.rows();
        assert_eq!(rows[1].sign, Sign::Nothing(Side::Theirs));
        assert_eq!(rows[1].offers, Some(Side::Theirs));
        assert_eq!(picked(m, Side::Theirs), "a\n");
    }

    /// One key added to the header by both, each in a place of its own, is
    /// one thing to pick; in the words such lines are only lines.
    #[test]
    fn a_header_key_added_by_both_is_picked() {
        let page = |a: &str, b: &str| format!("---\nkind: x\n{a}summary: y\n{b}---\nWords.\n");
        let (mine, theirs) = (page("", "topic: a\n"), page("topic: b\n", ""));
        let m = Merge::of(&page("", ""), &mine, &theirs);
        assert_eq!(m.text(), None);
        assert_eq!(picked(m.clone(), Side::Mine), mine);
        assert_eq!(picked(m, Side::Theirs), theirs);
        // Another key each is nothing to ask about.
        let m = Merge::of(&page("", ""), &page("", "area: a\n"), &theirs);
        assert_eq!(m.text(), Some(page("topic: b\n", "area: a\n")));
        let page = |a: &str, b: &str| format!("One.\n{a}Two.\n{b}");
        let m = Merge::of(&page("", ""), &page("", "to: a\n"), &page("to: b\n", ""));
        assert_eq!(m.text(), Some(page("to: b\n", "to: a\n")));
    }

    #[test]
    fn the_words_that_changed_are_marked() {
        let of = |was: &str, now: &str| now[difference(was, now)].to_owned();
        assert_eq!(of("four words here", "four other words here"), "other");
        // Taken out, added at an end, emptied, and letters of several bytes.
        assert!(of("a b c", "a c").len() <= 1);
        assert_eq!(of("a b", "a b c"), "b c");
        assert_eq!(of("a", ""), "");
        assert_eq!(
            of("y\u{f6} \u{e4}\u{e4}", "y\u{f6} \u{e4}\u{f6}"),
            "\u{e4}\u{f6}"
        );
        // Theirs beside what it was, and each side where both changed it.
        let marked = |m: &Merge| -> Vec<String> {
            let rows = m.rows();
            rows.iter()
                .map(|r| r.text[r.changed.clone()].to_owned())
                .collect()
        };
        let m = Merge::of("same\none two\n", "same\none two\n", "same\none new\n");
        assert_eq!(marked(&m), ["", "two", "new"]);
        let m = Merge::of("one two\n", "one mine\n", "one theirs\n");
        assert_eq!(marked(&m), ["theirs", "mine"]);
        // Lines that cannot be paired are not marked.
        let m = Merge::of("a\n", "a\n", "b\nc\n");
        assert_eq!(marked(&m), ["", "", ""]);
    }

    #[test]
    fn the_caret_stays_with_its_letter() {
        let m = Merge::of("a\nb\nc\n", "a\nb\nmine\n", "new\na\nb\nc\n");
        let (mine, both) = (m.mine(), m.text().unwrap());
        for (at, _) in mine.char_indices() {
            assert_eq!(both[m.moved(at)..], mine[at..]);
        }
        assert_eq!(m.moved(mine.len()), both.len());
    }

    /// Whatever the texts, one side alone comes out as it is, every line of
    /// each text is in one piece, in order, and no two lines run together.
    #[test]
    fn nothing_is_lost_or_made_up_in_any_texts() {
        let mut dice = 7u64;
        let mut roll = |n: u64| {
            dice = dice
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (dice >> 33) % n
        };
        let mut text = |from: &str| {
            let mut lines: Vec<String> = from.lines().map(str::to_owned).collect();
            for _ in 0..roll(4) {
                let at = roll(lines.len() as u64 + 1) as usize;
                match roll(3) {
                    0 if at < lines.len() => drop(lines.remove(at)),
                    1 if at < lines.len() => lines[at] = format!("line {}", roll(5)),
                    _ => lines.insert(at, format!("line {}", roll(5))),
                }
            }
            let end = if roll(3) == 0 { "" } else { "\n" };
            if lines.is_empty() {
                String::new()
            } else {
                lines.join("\n") + end
            }
        };
        for _ in 0..20_000 {
            let was = text("line 1\nline 2\nline 1\nline 3\nline 4\n");
            let (mine, theirs) = (text(&was), text(&was));
            let m = Merge::of(&was, &mine, &theirs);
            let all = |f: fn(&Piece) -> &Range<usize>, n: usize| {
                let at = m.pieces.iter().fold(0, |at, p| {
                    assert_eq!(f(p).start, at, "{was:?} {mine:?} {theirs:?}");
                    f(p).end
                });
                assert_eq!(at, n);
            };
            all(|p| &p.was, m.was.len());
            all(|p| &p.mine, m.mine.len());
            all(|p| &p.theirs, m.theirs.len());
            assert_eq!(Merge::of(&was, &mine, &was).text().as_ref(), Some(&mine));
            assert_eq!(
                Merge::of(&was, &was, &theirs).text().as_ref(),
                Some(&theirs)
            );
            assert_eq!(Merge::of(&was, &mine, &mine).text().as_ref(), Some(&mine));
            // Only a last line lacks its ending, so no two run together.
            for side in [Side::Mine, Side::Theirs] {
                let mut m = m.clone();
                for p in &mut m.pieces {
                    p.pick = Some(side);
                }
                let taken: Vec<&String> =
                    m.pieces.iter().flat_map(|p| m.taken(p).unwrap()).collect();
                for line in taken.iter().rev().skip(1) {
                    assert!(line.ends_with('\n'), "{was:?} {mine:?} {theirs:?}");
                }
            }
        }
    }
}
