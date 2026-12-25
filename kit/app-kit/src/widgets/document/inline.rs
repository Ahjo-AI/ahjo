//! One piece's words: its marks, links, pictures and breaks read, and each
//! drawn letter led back to its bytes.
//!
//! The lines are first joined into one string, so a mark may close on a
//! later line, and a break is one letter with the next line's prefix. One
//! pass finds what is not a plain letter; marks of emphasis are paired as
//! CommonMark pairs them.

use super::map::{Is, Piece, Reading, Span, Style};
use super::words::TAB;
use std::collections::HashMap;
use std::ops::Range;

/// The longest link target read. A bound, so brackets left open cost
/// little.
const TARGET: usize = 2048;

/// Lines kept as written: code and front matter.
pub(super) fn raw(text: &str, lines: &[Range<usize>]) -> Piece {
    let mut piece = Piece {
        bytes: lines[0].start..lines[lines.len() - 1].end,
        ..Piece::default()
    };
    for (n, line) in lines.iter().enumerate() {
        if n > 0 {
            let mut bytes = lines[n - 1].end..line.start;
            // Lines left out between the two are not the break's.
            if let Some(last) = text[bytes.clone()].rfind('\n')
                && text[bytes.clone()][..last].contains('\n')
            {
                bytes.start += last;
            }
            let is = match bytes.len() {
                1 => Is::Letters,
                _ => Is::Letter,
            };
            piece.push("\n", bytes, is);
        }
        let mut from = line.start;
        for part in text[line.clone()].split_inclusive('\t') {
            let letters = part.trim_end_matches('\t');
            if !letters.is_empty() {
                piece.push(letters, from..from + letters.len(), Is::Letters);
            }
            if letters.len() < part.len() {
                let tab = from + letters.len();
                piece.push(TAB, tab..tab + 1, Is::Letter);
            }
            from += part.len();
        }
    }
    piece
}

/// The length of the `[[target]]` or `[[target|words]]` that `rest` begins
/// with. It is in one line, holds no bracket, and has code only in its words.
pub fn wiki_len(rest: &str) -> Option<usize> {
    let inner = rest.strip_prefix("[[")?;
    let end = inner.find(['[', ']', '\n'])?;
    let target = inner[..end].split('|').next()?;
    let named = !target.trim().is_empty() && !target.contains('`');
    (named && inner[end..].starts_with("]]")).then_some(end + 4)
}

/// Reads the words in `lines`. In a table's cell `\|` is a bar, in code
/// too.
pub(super) fn read(text: &str, lines: &[Range<usize>], how: &Reading, cell: bool) -> Piece {
    let mut flat = Flat::default();
    for line in lines {
        if !flat.lines.is_empty() {
            flat.text.push('\n');
        }
        flat.lines.push((flat.text.len(), line.start));
        flat.text.push_str(&text[line.clone()]);
    }
    let first = lines[0].start;
    if flat.text.trim().is_empty() {
        return Piece {
            bytes: first..first,
            ..Piece::default()
        };
    }
    let mut scan = Scan {
        flat: &flat.text,
        how,
        cell,
        cuts: vec![],
        spans: vec![],
        code: vec![],
        marks: vec![],
        open: vec![],
        dead: 0,
    };
    scan.run();
    let (cuts, spans, code) = (scan.cuts, scan.spans, scan.code);
    let bytes = first..lines[lines.len() - 1].end;
    let spaces = Spaces {
        keeps_breaks: how.keeps_breaks,
        every: how.holds_caret(bytes.clone()),
    };
    let mut piece = flat.draw(cuts, spans, &code, spaces);
    piece.bytes = bytes;
    if let Some(lays) = how.lays {
        let links = lays(&piece.text);
        lay(&mut piece, links);
    }
    piece
}

/// Puts the page's own links over a piece's words, where no link or code
/// is already.
fn lay(piece: &mut Piece, mut links: Vec<(Range<usize>, String)>) {
    // Where each link or code begins, and how far those up to it reach.
    let mut there: Vec<(usize, usize)> = vec![];
    for s in &piece.spans {
        if matches!(s.style, Style::Link(_) | Style::Picture(_) | Style::Code) {
            let before = there.last().map_or(0, |(_, end)| *end);
            there.push((s.drawn.start, s.drawn.end.max(before)));
        }
    }
    links.sort_by_key(|(drawn, _)| drawn.start);
    let mut laid = 0;
    for (drawn, target) in links {
        let before = there.partition_point(|(start, _)| *start < drawn.end);
        let reach = there[..before].last().map_or(0, |(_, end)| *end);
        let taken = drawn.start < reach.max(laid);
        if taken || drawn.is_empty() || piece.text.get(drawn.clone()).is_none() {
            continue;
        }
        laid = drawn.end;
        let last = piece.text.floor_char_boundary(drawn.end - 1);
        if let (Some(a), Some(z)) = (piece.own(drawn.start), piece.own(last)) {
            piece.spans.push(Span {
                drawn,
                style: Style::Link(target),
                whole: a.start..z.end,
                inside: a.start..z.end,
            });
        }
    }
    sort(&mut piece.spans);
}

fn sort(spans: &mut [Span]) {
    spans.sort_by_key(|s| (s.whole.start, std::cmp::Reverse(s.whole.end)));
}

/// How the space between a piece's words is drawn.
#[derive(Clone, Copy)]
struct Spaces {
    /// A line broken in the text stays broken.
    keeps_breaks: bool,
    /// Each one is, not one for all that stand beside each other.
    every: bool,
}

/// A piece's lines as one string, and where each is in the text.
#[derive(Default)]
struct Flat {
    text: String,
    /// Each line's start here and in the text.
    lines: Vec<(usize, usize)>,
}

impl Flat {
    /// The text's byte for `i` here. The end of a line is before its
    /// break, and what follows the break past the next line's prefix.
    fn source(&self, i: usize) -> usize {
        let n = self.lines.partition_point(|(at, _)| *at <= i) - 1;
        let (at, source) = self.lines[n];
        source + i - at
    }

    fn bytes(&self, r: &Range<usize>) -> Range<usize> {
        self.source(r.start)..self.source(r.end)
    }

    fn draw(
        &self,
        mut cuts: Vec<Cut>,
        found: Vec<Found>,
        code: &[Range<usize>],
        spaces: Spaces,
    ) -> Piece {
        cuts.sort_by_key(|c| c.at.start);
        let mut piece = Piece::default();
        // Where each byte here is drawn.
        let mut drawn = vec![0; self.text.len() + 1];
        let mut code = code.iter().peekable();
        let mut i = 0;
        for cut in cuts.iter().map(Some).chain([None]) {
            let end = cut.map_or(self.text.len(), |c| c.at.start);
            while code.next_if(|c| c.end <= i).is_some() {}
            let in_code = code.peek().is_some_and(|c| c.start <= i && i < c.end);
            self.letters(i..end, in_code, spaces, &mut piece, &mut drawn);
            let Some(cut) = cut else { break };
            drawn[cut.at.clone()].fill(piece.text.len());
            let bytes = self.bytes(&cut.at);
            match &cut.what {
                What::Mark => {}
                What::Escape => {
                    piece.push(&self.text[cut.at.start + 1..cut.at.end], bytes, Is::Letter)
                }
                What::Break => piece.push("\n", bytes, Is::Letter),
                What::Unit(words) => piece.push(words, bytes, Is::Unit),
                What::Picture(words, target) => {
                    let words = self.text[words.clone()].replace('\n', " ");
                    let file = target.trim_end_matches('/').rsplit('/').next();
                    let words = match (words.trim(), file) {
                        ("", None | Some("")) => target,
                        ("", Some(file)) => file,
                        (words, _) => words,
                    };
                    piece.push(words, bytes, Is::Unit);
                }
            }
            i = cut.at.end;
        }
        drawn[self.text.len()] = piece.text.len();
        piece.spans = found
            .into_iter()
            .map(|f| Span {
                // The end of the last letter inside, before what follows.
                drawn: drawn[f.inside.start]..drawn[f.inside.end],
                style: f.style,
                whole: self.bytes(&f.whole),
                inside: self.bytes(&f.inside),
            })
            .filter(|s| !s.drawn.is_empty())
            .collect();
        sort(&mut piece.spans);
        piece
    }

    /// Draws letters no mark is among.
    fn letters(
        &self,
        r: Range<usize>,
        code: bool,
        spaces: Spaces,
        piece: &mut Piece,
        drawn: &mut [usize],
    ) {
        let b = self.text.as_bytes();
        let space = |i: usize| matches!(b[i], b' ' | b'\t' | b'\n');
        let mut from = r.start;
        let mut i = r.start;
        let flush = |piece: &mut Piece, drawn: &mut [usize], from: usize, to: usize| {
            for (n, d) in drawn[from..to].iter_mut().enumerate() {
                *d = piece.text.len() + n;
            }
            if from < to {
                let bytes = self.source(from)..self.source(to - 1) + 1;
                piece.push(&self.text[from..to], bytes, Is::Letters);
            }
        };
        while i < r.end {
            if !space(i) || (code && b[i] == b' ') {
                i += 1;
                continue;
            }
            let mut run = match code {
                true => i + 1,
                false => (i..r.end).find(|k| !space(*k)).unwrap_or(r.end),
            };
            let line = self.text[i..run].find('\n');
            let asked = !code && line.is_some_and(|n| self.text[i..i + n].ends_with("  "));
            let mut breaks = line.is_some();
            if spaces.every && b[i] != b'\n' && !asked {
                (run, breaks) = (i + 1, false);
            }
            let starts = piece.text.is_empty() && from == i && !code;
            if b[i] == b' ' && run == i + 1 && !starts {
                i = run;
                continue;
            }
            flush(piece, drawn, from, i);
            drawn[i..run].fill(piece.text.len());
            let hard = asked || (breaks && spaces.keeps_breaks && !code);
            // A break before the first word is not drawn.
            if !starts {
                let words = if hard { "\n" } else { " " };
                piece.push(words, self.bytes(&(i..run)), Is::Letter);
            }
            i = run;
            from = run;
        }
        flush(piece, drawn, from, r.end);
    }
}

/// What `words` in `<` and `>` lead to, if they are an address.
pub(super) fn address(words: &str) -> Option<String> {
    if words.contains(|c: char| c.is_whitespace() || matches!(c, '<' | '>')) {
        return None;
    }
    let is_scheme = words.split_once(':').is_some_and(|(s, to)| {
        (2..=32).contains(&s.len())
            && s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"+.-".contains(&c))
            && !to.is_empty()
    });
    if is_scheme {
        return Some(words.to_string());
    }
    let (name, host) = words.split_once('@')?;
    let is_mail = !name.is_empty() && host.contains('.') && !words.contains(['/', ':', '=']);
    is_mail.then(|| format!("mailto:{words}"))
}

/// A stretch drawn as something else than its letters.
struct Cut {
    at: Range<usize>,
    what: What,
}

enum What {
    /// Not drawn.
    Mark,
    /// A backslash and the letter it lets through.
    Escape,
    /// A break the writer asked for.
    Break,
    Unit(String),
    /// A picture by its words, which are here, or by where it is.
    Picture(Range<usize>, String),
}

struct Found {
    whole: Range<usize>,
    inside: Range<usize>,
    style: Style,
}

/// A run of `*`, `_` or `~~` that may open or close.
struct Mark {
    /// What of the run is not paired yet.
    left: Range<usize>,
    len: usize,
    sign: u8,
    opens: bool,
    closes: bool,
}

/// A `[` or `![` that may open a link or a picture.
struct Open {
    at: usize,
    picture: bool,
    /// How much was found before it.
    marks: usize,
    cuts: usize,
    spans: usize,
    code: usize,
}

struct Scan<'a> {
    flat: &'a str,
    how: &'a Reading<'a>,
    cell: bool,
    cuts: Vec<Cut>,
    spans: Vec<Found>,
    code: Vec<Range<usize>>,
    marks: Vec<Mark>,
    open: Vec<Open>,
    /// The first so many in `open` have a link inside, so are no links.
    dead: usize,
}

impl Scan<'_> {
    fn run(&mut self) {
        let b = self.flat.as_bytes();
        let ticks = ticks(b);
        let parens = parens(b);
        let mut i = 0;
        while i < b.len() {
            i = match b[i] {
                b'\\' => self.escape(i),
                b'`' => self.ticked(i, &ticks),
                b'<' => self.angled(i),
                b'!' if b.get(i + 1) == Some(&b'[') => self.opens(i, true),
                b'[' => self.wiki(i).unwrap_or_else(|| self.opens(i, false)),
                b']' => self.closes(i, &parens),
                b'*' | b'_' | b'~' => self.mark(i),
                b'h' => self.address(i).unwrap_or(i + 1),
                b'#' if self.how.refs => self.number(i),
                _ => i + 1,
            };
        }
        self.pair(0);
    }

    fn hide(&mut self, at: Range<usize>) {
        if !at.is_empty() {
            self.cuts.push(Cut {
                at,
                what: What::Mark,
            });
        }
    }

    fn escape(&mut self, i: usize) -> usize {
        let what = match self.flat.as_bytes().get(i + 1) {
            Some(b'\n') => What::Break,
            Some(c) if c.is_ascii_punctuation() => What::Escape,
            _ => return i + 1,
        };
        self.cuts.push(Cut { at: i..i + 2, what });
        i + 2
    }

    /// Code between runs of backticks as long as each other.
    fn ticked(&mut self, i: usize, ticks: &HashMap<usize, Vec<usize>>) -> usize {
        let b = self.flat.as_bytes();
        let len = b[i..].iter().take_while(|c| **c == b'`').count();
        let from = i + len;
        let ends = ticks.get(&len).map_or(&[][..], Vec::as_slice);
        let Some(&end) = ends.get(ends.partition_point(|at| *at < from)) else {
            return from;
        };
        let words = &self.flat[from..end];
        // A space at both ends is there to hold a backtick inside.
        let held = words.starts_with(' ') && words.ends_with(' ') && !words.trim().is_empty();
        let pad = usize::from(held);
        let inside = from + pad..end - pad;
        self.hide(i..inside.start);
        if self.cell {
            for (n, _) in self.flat[inside.clone()].match_indices("\\|") {
                let at = inside.start + n;
                self.cuts.push(Cut {
                    at: at..at + 2,
                    what: What::Escape,
                });
            }
        }
        self.hide(inside.end..end + len);
        self.code.push(inside.clone());
        self.spans.push(Found {
            whole: i..end + len,
            inside,
            style: Style::Code,
        });
        end + len
    }

    fn link(&mut self, whole: Range<usize>, inside: Range<usize>, target: String) {
        self.hide(whole.start..inside.start);
        self.hide(inside.end..whole.end);
        self.spans.push(Found {
            whole,
            inside,
            style: Style::Link(target),
        });
    }

    /// `<https://…>` or `<name@host>`.
    fn angled(&mut self, i: usize) -> usize {
        let rest = &self.flat[i + 1..];
        let Some(end) = rest.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>')) else {
            return i + 1;
        };
        let words = &rest[..end];
        let target = address(words).filter(|_| rest[end..].starts_with('>'));
        let Some(target) = target else {
            return i + 1;
        };
        let close = i + 1 + end;
        self.link(i..close + 1, i + 1..close, target);
        close + 1
    }

    fn wiki(&mut self, i: usize) -> Option<usize> {
        let names = self.how.names?;
        let end = i + wiki_len(&self.flat[i..])?;
        let inner = i + 2..end - 2;
        let words = &self.flat[inner.clone()];
        let (written, label) = match words.split_once('|') {
            Some((target, label)) => (target.trim_end_matches('\\'), Some(label)),
            None => (words, None),
        };
        let target = written.trim().to_string();
        let within = |part: &str, from: usize| {
            let at = from + part.len() - part.trim_start().len();
            at..at + part.trim().len()
        };
        let inside = match label.filter(|l| !l.trim().is_empty()) {
            Some(label) => within(label, inner.end - label.len()),
            None => match names(&target).filter(|n| !n.is_empty()) {
                Some(name) => {
                    self.cuts.push(Cut {
                        at: i..end,
                        what: What::Unit(name),
                    });
                    self.spans.push(Found {
                        whole: i..end,
                        inside: i..end,
                        style: Style::Link(target),
                    });
                    return Some(end);
                }
                None => {
                    // The page's own name, without its folder or a heading.
                    let all = within(written, inner.start);
                    let page = target.split('#').next()?.trim_end_matches('/');
                    let last = page.rsplit('/').next()?;
                    match last.is_empty() {
                        true => all,
                        false => all.start + page.len() - last.len()..all.start + page.len(),
                    }
                }
            },
        };
        self.link(i..end, inside, target);
        Some(end)
    }

    fn opens(&mut self, i: usize, picture: bool) -> usize {
        self.open.push(Open {
            at: i,
            picture,
            marks: self.marks.len(),
            cuts: self.cuts.len(),
            spans: self.spans.len(),
            code: self.code.len(),
        });
        i + 1 + usize::from(picture)
    }

    fn closes(&mut self, i: usize, parens: &HashMap<usize, usize>) -> usize {
        let Some(open) = self.open.pop() else {
            return i + 1;
        };
        let dead = self.open.len() < self.dead;
        self.dead = self.dead.min(self.open.len());
        if dead && !open.picture {
            return i + 1;
        }
        let from = open.at + 1 + usize::from(open.picture);
        let Some(target) = parens
            .get(&(i + 1))
            .filter(|end| **end - i < TARGET)
            .and_then(|end| target(&self.flat[i + 2..*end]))
        else {
            return i + 1;
        };
        let end = parens[&(i + 1)] + 1;
        if open.picture {
            self.marks.truncate(open.marks);
            self.cuts.truncate(open.cuts);
            self.spans.truncate(open.spans);
            self.code.truncate(open.code);
            self.cuts.push(Cut {
                at: open.at..end,
                what: What::Picture(from..i, target.clone()),
            });
            self.spans.push(Found {
                whole: open.at..end,
                inside: open.at..end,
                style: Style::Picture(target),
            });
            return end;
        }
        // A link without words would be nowhere on the page.
        if self.flat[from..i].trim().is_empty() {
            return i + 1;
        }
        self.pair(open.marks);
        // No link stands in another: the outer one leads.
        let inner = self.spans.split_off(open.spans);
        let inner = (inner.into_iter()).filter(|s| !matches!(s.style, Style::Link(_)));
        self.spans.extend(inner);
        self.dead = self.open.len();
        self.link(open.at..end, from..i, target);
        end
    }

    fn mark(&mut self, i: usize) -> usize {
        let b = self.flat.as_bytes();
        let sign = b[i];
        let len = b[i..].iter().take_while(|c| **c == sign).count();
        let end = i + len;
        if sign == b'~' && len != 2 {
            return end;
        }
        let before = self.flat[..i].chars().next_back().unwrap_or(' ');
        let after = self.flat[end..].chars().next().unwrap_or(' ');
        let punct = |c: char| !c.is_alphanumeric() && !c.is_whitespace();
        let left =
            !after.is_whitespace() && (!punct(after) || before.is_whitespace() || punct(before));
        let right =
            !before.is_whitespace() && (!punct(before) || after.is_whitespace() || punct(after));
        // Inside a word `_` is a letter.
        let word = sign == b'_';
        let opens = left && (!word || !right || punct(before));
        let closes = right && (!word || !left || punct(after));
        if opens || closes {
            self.marks.push(Mark {
                left: i..end,
                len,
                sign,
                opens,
                closes,
            });
        }
        end
    }

    /// Pairs the marks found since the `from`th, each with the nearest
    /// before it that fits. What is left over is letters.
    fn pair(&mut self, from: usize) {
        let mut marks = self.marks.split_off(from);
        let mut open: Vec<usize> = vec![];
        // How far down each kind of closer has looked in vain.
        let mut looked = [0usize; 18];
        for c in 0..marks.len() {
            while marks[c].closes && !marks[c].left.is_empty() {
                let (sign, len, both) = (marks[c].sign, marks[c].len, marks[c].opens);
                let kind = match sign {
                    b'*' => 0,
                    b'_' => 1,
                    _ => 2,
                };
                let key = kind * 6 + len % 3 * 2 + usize::from(both);
                let fits = |o: &Mark| {
                    let odd = (o.closes || both)
                        && (o.len + len).is_multiple_of(3)
                        && !len.is_multiple_of(3);
                    o.sign == sign && !odd
                };
                let Some(n) = (looked[key]..open.len())
                    .rev()
                    .find(|n| fits(&marks[open[*n]]))
                else {
                    looked[key] = open.len();
                    break;
                };
                let o = open[n];
                let two = marks[o].left.len() >= 2 && marks[c].left.len() >= 2;
                let len = 1 + usize::from(two);
                let inside = marks[o].left.end..marks[c].left.start;
                let whole = inside.start - len..inside.end + len;
                marks[o].left.end -= len;
                marks[c].left.start += len;
                self.hide(whole.start..inside.start);
                self.hide(inside.end..whole.end);
                let style = match (sign, two) {
                    (b'~', _) => Style::Struck,
                    (_, true) => Style::Bold,
                    _ => Style::Em,
                };
                self.spans.push(Found {
                    whole,
                    inside,
                    style,
                });
                open.truncate(n + usize::from(!marks[o].left.is_empty()));
                for l in &mut looked {
                    *l = (*l).min(open.len());
                }
            }
            if marks[c].opens && !marks[c].left.is_empty() {
                open.push(c);
            }
        }
    }

    /// A web address written bare.
    fn address(&mut self, i: usize) -> Option<usize> {
        let rest = &self.flat[i..];
        let scheme = (["https://", "http://"].iter()).find(|s| rest.starts_with(**s))?;
        let ends = |c: char| c.is_whitespace() || "()[]<>`|\\".contains(c);
        let url = &rest[..rest.find(ends).unwrap_or(rest.len())];
        let url = url.trim_end_matches(|c| "*_~\"'.,;:!?".contains(c));
        if url.len() <= scheme.len() {
            return None;
        }
        let end = i + url.len();
        self.link(i..end, i..end, url.to_string());
        Some(end)
    }

    /// `#123`, an issue or a pull request.
    fn number(&mut self, i: usize) -> usize {
        let b = self.flat.as_bytes();
        let digits = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
        let end = i + 1 + digits;
        let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        if digits > 0
            && !word(self.flat[..i].chars().next_back())
            && !word(self.flat[end..].chars().next())
        {
            self.link(i..end, i..end, self.flat[i..end].to_string());
        }
        end
    }
}

/// A link's target from what stands in its parentheses, a title left out.
fn target(inside: &str) -> Option<String> {
    let inside = inside.trim();
    let target = match inside.strip_prefix('<').and_then(|t| t.split_once('>')) {
        Some((target, _)) => target,
        None => match inside.find([' ', '\t']) {
            Some(n) if inside[n..].trim_start().starts_with(['"', '\'']) => &inside[..n],
            _ => inside,
        },
    };
    (!target.is_empty() && !target.contains('\n')).then(|| target.to_string())
}

/// Where the runs of backticks of each length are.
fn ticks(b: &[u8]) -> HashMap<usize, Vec<usize>> {
    let mut runs: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut i = 0;
    while i < b.len() {
        let len = b[i..].iter().take_while(|c| **c == b'`').count();
        if len > 0 {
            runs.entry(len).or_default().push(i);
        }
        i += len.max(1);
    }
    runs
}

/// Where the parenthesis opened after each `]` closes.
fn parens(b: &[u8]) -> HashMap<usize, usize> {
    let mut pairs = HashMap::new();
    let mut open = vec![];
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'(' => open.push(i),
            b')' => {
                if let Some(at) = open.pop()
                    && at > 0
                    && b[at - 1] == b']'
                {
                    pairs.insert(at, i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    pairs
}
