//! A selection's text as it was written, not as it was laid out: rows that
//! are one line come out as one line.
//!
//! A line the terminal wrapped is marked in the grid, and alacritty joins
//! it. That is all a shell needs. Agents break their long lines themselves,
//! and nothing marks those rows, so in an agent's pane such a break is told
//! by its shape: the next row starts under this one's text, and its first
//! word had no room left on this one. The rows are judged whole, also where
//! only a part of one is selected.
//!
//! Claude Code cuts a tool's output by character instead, at a fixed column
//! ([`Output::Cut`]).
//!
//! A break stays wherever the shape does not say. Rows printed before the
//! window was resized are such a case, as are the commands Codex says it ran,
//! which have a `│` before each row. One case reads wrong: a real line whose
//! next one begins with a word that had no room left on it looks the same as
//! a wrapped one and is joined. Rows of one word each, as in a list of paths,
//! are left alone for that reason.

use super::links::{BOX_MARGIN, margin};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::selection::SelectionType;
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;

/// The selection's text. With the id of the `agent` that drew it, without
/// the breaks the agent made to fit its lines.
pub fn selected<T>(term: &Term<T>, agent: Option<&str>) -> Option<String> {
    let selection = term.selection.as_ref()?;
    let Some(agent) = agent.filter(|_| selection.ty != SelectionType::Block) else {
        return term.selection_to_string();
    };
    let range = selection.to_range(term)?;
    let rows = Rows::read(term, agent, range.start.line, range.end.line);
    let mut out = String::new();
    let mut from = range.start;
    // A space stood at the last break taken out; it goes with what follows.
    let mut gap = false;
    for line in range.start.line.0..range.end.line.0 {
        if std::mem::take(&mut gap) {
            out.push(' ');
        }
        let end = Point::new(Line(line), term.last_column());
        let Some(joint) = rows.joint(line) else {
            // Freehand's gutter is not text: a selection of the text beside
            // it has none of it.
            if rows.guttered(line + 1) && !rows.wrapped(line) && range.start.column.0 >= GUTTER {
                if from <= end {
                    out += &term.bounds_to_string(from, end);
                }
                out.push('\n');
                from = Point::new(Line(line + 1), Column(GUTTER));
            }
            continue;
        };
        out += term.bounds_to_string(from, end).trim_end();
        gap = joint.space && !out.is_empty();
        from = Point::new(Line(line + 1), Column(joint.next));
    }
    // A selection can end in the indentation of a row that goes on.
    if from <= range.end {
        if gap {
            out.push(' ');
        }
        out += &term.bounds_to_string(from, range.end);
    }
    if selection.ty == SelectionType::Lines {
        out.push('\n');
    }
    Some(out)
}

/// How a row goes on in the next one: whether a space stood at the break,
/// and the column the rest starts in.
#[derive(Debug, PartialEq)]
struct Joint {
    space: bool,
    next: usize,
}

/// A row without the blanks after its text.
struct Row {
    /// Each character with its column. A no-break space, which Claude Code
    /// sets after its marks, reads as a space.
    chars: Vec<(usize, char)>,
    /// The column after the text.
    end: usize,
    /// Where the text starts, and where it starts after a bullet
    /// ([`margin`]).
    lead: usize,
    after_bullet: Option<usize>,
    /// The terminal wrapped this row into the next.
    wrapped: bool,
    /// Freehand's gutter stands before the text ([`GUTTER`]).
    gutter: Option<Gutter>,
}

#[derive(Clone, Copy, PartialEq)]
enum Gutter {
    /// ` ├─ `: a part of the answer begins.
    Begins,
    /// ` │  `.
    GoesOn,
}

impl Row {
    fn blank(&self) -> bool {
        self.chars.is_empty()
    }

    fn first(&self) -> Option<char> {
        self.text().next()
    }

    fn text(&self) -> impl Iterator<Item = char> + '_ {
        self.chars.iter().map(|(_, c)| *c).skip_while(|c| *c == ' ')
    }

    /// The cells the first word takes.
    fn first_word(&self) -> usize {
        self.chars
            .iter()
            .find(|(col, c)| *col > self.lead && *c == ' ')
            .map_or(self.end, |(col, _)| *col)
            - self.lead
    }

    /// The cells the last word takes.
    fn last_word(&self) -> usize {
        self.chars
            .iter()
            .rfind(|(_, c)| *c == ' ')
            .map_or(self.end, |(col, _)| self.end - col - 1)
    }

    /// An item of a list, or a turn or a result of its own.
    fn starts_item(&self) -> bool {
        if self.gutter == Some(Gutter::Begins) {
            return true;
        }
        let mark: String = self.text().take_while(|c| *c != ' ').collect();
        if self.text().count() == mark.chars().count() {
            return false;
        }
        let number = mark.strip_suffix(['.', ')']);
        number.is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            || matches!(
                mark.as_str(),
                "-" | "*" | "+" | "•" | "●" | "⎿" | "└" | "❯" | "›" | "■"
            )
    }

    /// Ends in the `-` or `/` of a word, where Codex breaks one, and `next`
    /// does not begin as another word would.
    fn breaks_a_word(&self, next: &Row) -> bool {
        if matches!(next.first(), Some('-' | '/' | '&' | '|' | ';' | '<' | '>')) {
            return false;
        }
        let word: Vec<char> = self
            .chars
            .iter()
            .rev()
            .map(|(_, c)| *c)
            .take_while(|c| *c != ' ')
            .collect();
        matches!(word.first(), Some('-' | '/')) && word.iter().any(|c| c.is_alphanumeric())
    }

    /// The cells of the first word up to where Codex could break it.
    fn first_piece(&self) -> usize {
        self.chars
            .iter()
            .find(|(col, c)| *col > self.lead && matches!(c, ' ' | '-' | '/'))
            .map_or(self.end, |(col, c)| col + usize::from(*c != ' '))
            - self.lead
    }

    /// One word, whatever bullet stands before it.
    fn one_word(&self) -> bool {
        let text = self.after_bullet.unwrap_or(self.lead);
        !self.chars.iter().any(|(col, c)| *col >= text && *c == ' ')
    }

    /// A shell line that says itself that it goes on in the next.
    fn continued(&self) -> bool {
        self.chars.last().is_some_and(|(_, c)| *c == '\\')
    }

    /// A comment in code: what follows must not become part of it.
    fn comment(&self) -> bool {
        let mark: String = self.text().take_while(|c| *c != ' ').collect();
        mark.starts_with("//") || (!mark.is_empty() && mark.chars().all(|c| c == '#'))
    }

    /// Its text ends by `edge`, or the terminal wrapped it.
    fn fits(&self, edge: usize) -> bool {
        self.end <= edge || self.wrapped
    }

    /// Drawn: a box, a table or a rule.
    fn drawn(&self) -> bool {
        self.text().any(|c| ('\u{2500}'..='\u{257f}').contains(&c))
    }
}

/// How far short of the edge agents wrap by word, at most.
const WRAP_MARGIN: usize = 2;

/// How far either side of the selection rows are read, for the block of
/// output one is in.
const BLOCK: i32 = 200;

/// Where Claude Code draws the mark of a tool's output, and the output.
const RESULT_MARK: usize = 2;
const RESULT_TEXT: usize = 5;

/// The cells of the gutter Freehand draws left of an answer.
const GUTTER: usize = 4;

/// Where a command goes on under its `● Bash(`.
const COMMAND_TEXT: usize = 6;

/// The rows of a selection and those around them, from line `first`.
struct Rows {
    rows: Vec<Row>,
    /// What each row is of a tool's output.
    outputs: Vec<Output>,
    first: i32,
    cols: usize,
    /// Codex drew them: it breaks words after a `-` or a `/`.
    codex: bool,
}

impl Rows {
    fn read<T>(term: &Term<T>, agent: &str, from: Line, to: Line) -> Self {
        let grid = term.grid();
        let cols = term.columns();
        let first = (from.0 - BLOCK).max(grid.topmost_line().0);
        let last = (to.0 + BLOCK).min(grid.bottommost_line().0);
        let rows: Vec<Row> = (first..=last)
            .map(|line| {
                let mut chars = Vec::new();
                let mut end = 0;
                for col in 0..cols {
                    let cell = &grid[Line(line)][Column(col)];
                    if cell
                        .flags
                        .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                    {
                        continue;
                    }
                    let c = if cell.c == '\u{a0}' { ' ' } else { cell.c };
                    chars.push((col, c));
                    if c != ' ' {
                        let wide = cell.flags.contains(Flags::WIDE_CHAR);
                        end = col + 1 + usize::from(wide);
                    }
                }
                chars.retain(|(col, _)| *col < end);
                let gutter = gutter(&chars);
                if gutter.is_some() {
                    // The text keeps its columns.
                    for (_, c) in chars.iter_mut().take(GUTTER) {
                        *c = ' ';
                    }
                    if chars.iter().all(|(_, c)| *c == ' ') {
                        chars.clear();
                        end = 0;
                    }
                }
                let (text, cells): (Vec<char>, Vec<_>) = chars
                    .iter()
                    .map(|&(col, c)| (c, Some(Point::new(Line(line), Column(col)))))
                    .unzip();
                let (lead, after_bullet) = margin(&text, &cells);
                Row {
                    chars,
                    end,
                    lead,
                    after_bullet,
                    wrapped: grid[Line(line)][Column(cols - 1)]
                        .flags
                        .contains(Flags::WRAPLINE),
                    gutter,
                }
            })
            .collect();
        Rows {
            outputs: outputs(&rows, cols),
            rows,
            first,
            cols,
            codex: agent == "codex",
        }
    }

    fn at(&self, line: i32) -> Option<&Row> {
        self.rows.get(usize::try_from(line - self.first).ok()?)
    }

    fn guttered(&self, line: i32) -> bool {
        self.at(line).is_some_and(|r| r.gutter.is_some())
    }

    fn wrapped(&self, line: i32) -> bool {
        self.at(line).is_some_and(|r| r.wrapped)
    }

    /// How the row on `line` goes on in the next, when a program broke one
    /// line over the two. A row the terminal wrapped is not one of these.
    fn joint(&self, line: i32) -> Option<Joint> {
        let at = (line - self.first) as usize;
        let (row, next) = (self.rows.get(at)?, self.rows.get(at + 1)?);
        if row.wrapped || row.blank() || next.blank() || row.drawn() || next.drawn() {
            return None;
        }
        let cut_at = self.cols.saturating_sub(BOX_MARGIN);
        let output = self.outputs[at];
        if output == Output::Unknown && (row.end == cut_at || row.end + 1 == cut_at) {
            return None;
        }
        if output == Output::Cut {
            let edge = cut_at;
            // A space at the cut is the next row's first, or was this row's
            // last, which does not show.
            return (next.lead >= RESULT_TEXT && (row.end == edge || row.end + 1 == edge)).then(
                || Joint {
                    space: row.end + 1 == edge,
                    next: RESULT_TEXT,
                },
            );
        }
        // The row a line starts on says where its text does.
        let mut start = at;
        while start > 0 && self.rows[start - 1].wrapped {
            start -= 1;
        }
        let head = &self.rows[start];
        let command = head.first() == Some('●') && next.lead == COMMAND_TEXT;
        let under = next.lead == head.lead || Some(next.lead) == head.after_bullet || command;
        let edge = self.cols.saturating_sub(WRAP_MARGIN);
        if !under
            || next.starts_item()
            || row.continued()
            || head.comment()
            || next.comment()
            || row.end + 1 + next.first_word() <= edge
        {
            return None;
        }
        // A word too long for any row is broken inside, but only where it
        // filled its row: some programs start it on a row of its own.
        let inside = (row.end + 1 >= self.cols
            && row.last_word() + next.first_word() > edge.saturating_sub(next.lead))
            || (self.codex && row.breaks_a_word(next) && row.end + next.first_piece() > edge);
        let full = next.end + 1 >= self.cols;
        if !inside && row.one_word() && next.one_word() && !full {
            return None;
        }
        Some(Joint {
            space: !inside,
            next: next.lead,
        })
    }
}

/// What each row is of a tool's output that Claude Code cut by character,
/// [`BOX_MARGIN`] columns short of the edge. It wraps some output by word
/// instead, which goes nearer the edge on one row or another. The live
/// screen has no rows above it, so the mark that begins the output can be
/// out of reach.
fn outputs(rows: &[Row], cols: usize) -> Vec<Output> {
    let edge = cols.saturating_sub(BOX_MARGIN);
    let inside = |r: &Row| r.blank() || r.lead >= RESULT_TEXT;
    let mut all = Vec::with_capacity(rows.len());
    // A block is a row further left and those inside it.
    while let Some(top) = rows.get(all.len()) {
        let rest = &rows[all.len() + 1..];
        let block = 1 + rest.iter().take_while(|r| inside(r)).count();
        let fits = rows[all.len()..][..block].iter().all(|r| r.fits(edge));
        let output = if inside(top) && fits {
            Output::Unknown
        } else if top.first() == Some('⎿') && top.lead == RESULT_MARK && fits {
            Output::Cut
        } else {
            Output::No
        };
        all.resize(all.len() + block, output);
    }
    all
}

/// The gutter a row begins with, as Freehand draws it: a line in the second
/// column. What is drawn after it, such as a table, is the answer's.
fn gutter(chars: &[(usize, char)]) -> Option<Gutter> {
    let at = |i: usize| chars.get(i).map_or(' ', |(_, c)| *c);
    match [at(0), at(1), at(2), at(3)] {
        [' ', '│', ' ', ' '] => Some(Gutter::GoesOn),
        [' ', '├', '─', ' '] => Some(Gutter::Begins),
        _ => None,
    }
}

/// What a row is of a tool's output in Claude Code.
#[derive(Clone, Copy, PartialEq)]
enum Output {
    /// Cut by character.
    Cut,
    /// It may be: the rows read begin inside it.
    Unknown,
    /// Not output, or output wrapped by word.
    No,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::screen::Screen;
    use alacritty_terminal::index::Side;
    use alacritty_terminal::selection::Selection;

    /// What copying from `from` to `to` (row, column) gives in a window of
    /// `cols` columns that shows `rows`.
    fn copy_part(cols: usize, rows: &[&str], from: (i32, usize), to: (i32, usize)) -> String {
        copy_from(Some("claude-code"), cols, rows, from, to)
    }

    fn copy_from(
        agent: Option<&str>,
        cols: usize,
        rows: &[&str],
        from: (i32, usize),
        to: (i32, usize),
    ) -> String {
        let mut s = Screen::new(cols, 40);
        s.feed(rows.join("\r\n").as_bytes());
        let at = |(row, col)| Point::new(Line(row), Column(col));
        let mut selection = Selection::new(SelectionType::Simple, at(from), Side::Left);
        selection.update(at(to), Side::Right);
        s.term.selection = Some(selection);
        selected(&s.term, agent).unwrap()
    }

    fn copy(cols: usize, rows: &[&str]) -> String {
        copy_part(cols, rows, (0, 0), (rows.len() as i32 - 1, cols - 1))
    }

    #[test]
    fn a_line_the_terminal_wrapped_is_copied_as_one() {
        assert_eq!(
            copy_part(
                20,
                &["$ echo aaaaaaaa bbbbbbbb cccccccc", "next"],
                (0, 0),
                (2, 19)
            ),
            "$ echo aaaaaaaa bbbbbbbb cccccccc\nnext"
        );
    }

    /// The lines Freehand and Codex were asked to print for the fixtures
    /// below, which are their rows at 80 columns.
    const COMMANDS: &str = "cargo nextest run -p ahjo-terminals-app --test page -- selection_copies_when_mouse_releases_outside_the_tile --no-capture --retries 0 --test-threads 4
export LONG=/srv/example-worktrees/copy-lines/target/debug/build/ahjo-terminals-app-0123456789abcdef/out/generated_long_name_for_wrapping_tests.rs && echo \"$LONG\"
git status
cd /srv/example && git fetch origin && git rebase origin/main && git push origin HEAD:main
echo done";

    #[test]
    fn commands_freehand_wrapped_are_copied_as_written_without_its_gutter() {
        // Freehand 0.1.5.
        let rows = [
            " \u{251c}\u{2500} cargo nextest run -p ahjo-terminals-app --test page --",
            " \u{2502}  selection_copies_when_mouse_releases_outside_the_tile --no-capture --retries",
            " \u{2502}  0 --test-threads 4",
            " \u{2502}  export",
            " \u{2502}  LONG=/srv/example-worktrees/copy-lines/target/debug/build/ahjo-terminals-app",
            " \u{2502}  -0123456789abcdef/out/generated_long_name_for_wrapping_tests.rs && echo",
            " \u{2502}  \"$LONG\"",
            " \u{2502}  git status",
            " \u{2502}  cd /srv/example && git fetch origin && git rebase origin/main && git push",
            " \u{2502}  origin HEAD:main",
            " \u{2502}  echo done",
            " \u{2502}",
            " \u{2502}  Terminals wrap long lines.",
        ];
        assert_eq!(copy_part(80, &rows, (0, 4), (10, 12)), COMMANDS);
        assert_eq!(
            copy_part(80, &rows, (7, 4), (12, 30)),
            "git status\ncd /srv/example && git fetch origin && git rebase origin/main && \
             git push origin HEAD:main\necho done\n\nTerminals wrap long lines."
        );
        // The rows are judged whole when a selection holds parts of them.
        assert_eq!(copy_part(80, &rows, (0, 51), (1, 12)), "page -- selection");
        // One that ends in the next row's gutter has nothing of it.
        assert_eq!(copy_part(80, &rows, (0, 51), (1, 1)), "page --");
    }

    #[test]
    fn commands_codex_wrapped_are_copied_as_written() {
        // Codex 0.179.0, which breaks a word after a dash or a slash.
        let rows = [
            "\u{2022} cargo nextest run -p ahjo-terminals-app --test page --",
            "  selection_copies_when_mouse_releases_outside_the_tile --no-capture --retries 0",
            "  --test-threads 4",
            "  export LONG=/srv/example-worktrees/copy-lines/target/debug/build/ahjo-",
            "  terminals-app-0123456789abcdef/out/generated_long_name_for_wrapping_tests.rs",
            "  && echo \"$LONG\"",
            "  git status",
            "  cd /srv/example && git fetch origin && git rebase origin/main && git push",
            "  origin HEAD:main",
            "  echo done",
        ];
        assert_eq!(
            copy_from(Some("codex"), 80, &rows, (0, 2), (9, 10)),
            COMMANDS.replace('\n', "\n  ")
        );
    }

    #[test]
    fn a_space_after_a_dash_or_a_slash_stays() {
        let rows = ["  rsync --archive source/", "  destination"];
        assert_eq!(copy(30, &rows), "  rsync --archive source/ destination");
        for next in ["&& echo done", "/srv/a/backup", "--delete-after"] {
            let rows = ["  rsync --archive source/", &format!("  {next}")];
            assert_eq!(
                copy_from(Some("codex"), 28, &rows, (0, 0), (1, 27)),
                format!("  rsync --archive source/ {next}")
            );
        }
    }

    #[test]
    fn a_shell_s_own_lines_and_a_list_of_paths_stay() {
        let log = [
            "2026-01-02T03:04:05Z INFO started",
            "2026-01-02T03:04:06Z INFO stopped",
        ];
        assert_eq!(copy_from(None, 40, &log, (0, 0), (1, 39)), log.join("\n"));
        let paths = [
            "  /srv/example/areas/one.rs",
            "  /srv/example/areas/two.rs",
            "  /srv/example/areas/three.rs",
        ];
        assert_eq!(copy(40, &paths), paths.join("\n"));
        let marked = [
            "\u{25cf} /srv/example/areas/one.rs",
            "  /srv/example/areas/two.rs",
        ];
        assert_eq!(copy(40, &marked), marked.join("\n"));
        // Folders, where Codex would have put more on the first row.
        let folders = ["  areas/terminals/one/", "  areas/terminals/fixtures/two/"];
        assert_eq!(
            copy_from(Some("codex"), 40, &folders, (0, 0), (1, 39)),
            folders.join("\n")
        );
    }

    #[test]
    fn whole_lines_and_a_selection_made_upwards_are_joined_too() {
        let mut s = Screen::new(30, 10);
        s.feed(b"  one line that an agent has\r\n  wrapped\r\nnext");
        let at = |row, col| Point::new(Line(row), Column(col));
        let mut up = Selection::new(SelectionType::Simple, at(1, 8), Side::Right);
        up.update(at(0, 2), Side::Left);
        s.term.selection = Some(up);
        let line = "one line that an agent has wrapped";
        assert_eq!(selected(&s.term, Some("grok")).unwrap(), line);
        let mut lines = Selection::new(SelectionType::Lines, at(0, 4), Side::Left);
        lines.update(at(1, 4), Side::Right);
        s.term.selection = Some(lines);
        assert_eq!(
            selected(&s.term, Some("grok")).unwrap(),
            format!("  {line}\n")
        );
    }

    #[test]
    fn a_line_both_the_terminal_and_the_agent_wrapped_is_one() {
        // The terminal wrapped the first row; the agent broke the line after
        // the second, and went on under the text of the first.
        assert_eq!(
            copy_part(
                20,
                &["  aaaa bbbb cccc dddd eeee ffff gggg hh", "  iiii"],
                (0, 0),
                (2, 19)
            ),
            "  aaaa bbbb cccc dddd eeee ffff gggg hh iiii"
        );
    }

    #[test]
    fn line_ends_with_room_left_and_new_items_stay() {
        let rows = [
            "Run these:",
            "  cd /srv/ahjo",
            "  git fetch origin",
            "- one item that reaches the edge",
            "- another",
            "1. a step that reaches the edge",
            "2. another",
            "",
            "after a blank row",
        ];
        assert_eq!(copy(35, &rows), rows.join("\n"));
    }

    #[test]
    fn text_after_a_bullet_goes_on_under_its_text() {
        assert_eq!(
            copy(
                38,
                &[
                    "\u{25cf} The first sentence is long enough",
                    "  to go on over the edge.",
                    "",
                    "  1. and so is this step in the list,",
                    "     which goes on",
                ]
            ),
            "\u{25cf} The first sentence is long enough to go on over the edge.\n\n  \
             1. and so is this step in the list, which goes on"
        );
    }

    #[test]
    fn output_claude_code_cut_by_character_is_put_together_as_it_was() {
        // At 40 columns the output is cut at column 35: inside a word, before
        // a space and after one. A shorter row is a real end.
        assert_eq!(
            copy(
                40,
                &[
                    "\u{25cf} Bash(make)",
                    "  \u{23bf}\u{a0} aaaaaaaaaa bbbbbbbbbb cccccccc",
                    "     cc dddddddddd eeeeeeeeee fffff",
                    "      gggggggggg hhhhhhhhhh iiiiii",
                    "     jjjjjjjjjj",
                    "     a real line end, then a word",
                    "     incomprehensibilities",
                ]
            ),
            "\u{25cf} Bash(make)\n  \u{23bf}\u{a0} aaaaaaaaaa bbbbbbbbbb cccccccccc dddddddddd \
             eeeeeeeeee fffff gggggggggg hhhhhhhhhh iiiiii jjjjjjjjjj\n     \
             a real line end, then a word\n     incomprehensibilities"
        );
    }

    #[test]
    fn a_table_and_a_rule_stay_as_drawn() {
        let rows = [
            "\u{250c}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2510}",
            "\u{2502} ab   \u{2502}",
            "\u{2502} cd   \u{2502}",
        ];
        assert_eq!(copy(9, &rows), rows.join("\n"));
    }

    #[test]
    fn output_whose_start_is_out_of_reach_keeps_its_breaks_at_the_cut() {
        // The live screen begins inside the output: a break at the cut may
        // be in the middle of a word, so none is guessed.
        let rows = [
            "     aaaaaaaaaa bbbbbbbbbb cccccccc",
            "     cc dddddddddd eeeeeeeeee fffff",
        ];
        assert_eq!(copy(40, &rows), rows.join("\n"));
    }

    #[test]
    fn code_that_ends_its_own_lines_keeps_them() {
        let rows = [
            "  cargo nextest run --all-tests \\",
            "  --no-capture-of-anything",
            "  # a comment that is quite long here",
            "  rm -rf target",
            "  // a comment in a program, as long",
            "  let_it_be_a_call();",
            "  a call that is as long as the row();",
            "  // a comment after it",
        ];
        assert_eq!(copy(38, &rows), rows.join("\n"));
    }

    #[test]
    fn wide_characters_count_the_cells_they_take() {
        // Nine characters in eighteen cells leave no room for the next word.
        assert_eq!(
            copy(
                24,
                &[
                    "  \u{65e5}\u{672c}\u{8a9e}\u{65e5}\u{672c}\u{8a9e}\u{65e5}\u{672c}\u{8a9e}",
                    "  word again"
                ]
            ),
            "  \u{65e5}\u{672c}\u{8a9e}\u{65e5}\u{672c}\u{8a9e}\u{65e5}\u{672c}\u{8a9e} word again"
        );
    }
}
