//! Recognition of native harness screens. Recognition does not send keys.
use crate::Screen;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Harness {
    Claude,
    Codex,
    Pi,
    Grok,
    Antigravity,
    Freehand,
}

fn lines(screen: &Screen) -> Vec<String> {
    lines_from(screen, 0)
}

/// The screen's text from column `left` on.
fn lines_from(screen: &Screen, left: usize) -> Vec<String> {
    screen
        .rows
        .iter()
        .map(|row| {
            row.iter()
                .skip(left)
                .filter(|cell| cell.width != 0)
                .map(|cell| {
                    if cell.text.is_empty() {
                        " "
                    } else {
                        cell.text.as_str()
                    }
                })
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

/// A row of only `─` or `━`: the rules Claude draws around its editor.
fn rule(line: &str) -> bool {
    let line = line.trim();
    !line.is_empty() && line.chars().all(|c| c == '─' || c == '━')
}

/// The active prompt. Claude's editor is its last two rules with the
/// prompt right under the first, and it may draw any number of rows under
/// its footer (its background agents, one a row), so there it is wherever
/// it is. Nothing under it starts with the prompt glyph: a screen ending
/// in a menu (`❯ 1. Yes`) or whose last rules hold no prompt falls through,
/// so an editor quoted in history is never taken for it.
/// Otherwise the active prompt is near the bottom; older prompt glyphs
/// belong to history.
fn prompt_row(harness: Harness, rows: &[String]) -> Option<usize> {
    let glyph = match harness {
        Harness::Claude => '❯',
        Harness::Codex => '›',
        Harness::Pi | Harness::Grok | Harness::Antigravity | Harness::Freehand => return None,
    };
    let prompt = |i: usize| rows[i].trim_start().starts_with(glyph);
    if harness == Harness::Claude {
        let close = rows.iter().rposition(|line| rule(line));
        let open = close.and_then(|close| rows[..close].iter().rposition(|line| rule(line)));
        if let (Some(open), Some(close)) = (open, close)
            && open + 1 < close
            && prompt(open + 1)
            && !(close + 1..rows.len()).any(prompt)
        {
            return Some(open + 1);
        }
    }
    let start = rows
        .iter()
        .rposition(|line| !line.trim().is_empty())?
        .saturating_sub(7);
    (start..rows.len()).rev().find(|&i| prompt(i))
}

/// The active status is the nearest nonempty row within five rows above the
/// editor, ignoring the horizontal rule Claude draws around it. A `└ …` row
/// is never the status and does not count toward the five, for any harness:
/// Codex hangs them under its status (the running command, a tip).
fn status_above(rows: &[String], editor: usize) -> Option<&str> {
    rows[..editor]
        .iter()
        .rev()
        .map(|line| line.trim())
        .filter(|line| !line.starts_with("└ "))
        .take(5)
        .find(|line| !line.is_empty() && !rule(line))
}

/// Claude Code says a turn runs in its footer, the rows under the editor's
/// closing rule up to the first blank one: `esc to interrupt` there, from
/// the moment it takes a message, whatever its status row shows.
fn footer_busy(harness: Harness, rows: &[String], editor: usize) -> bool {
    if harness != Harness::Claude {
        return false;
    }
    let Some(close) = rows[editor + 1..].iter().position(|line| rule(line)) else {
        return false;
    };
    rows[editor + 2 + close..]
        .iter()
        .take_while(|line| !line.trim().is_empty())
        .any(|line| line.contains("esc to interrupt"))
}

/// Whether the harness is currently running a turn.
pub fn working(harness: Harness, screen: &Screen) -> bool {
    // The opt-in banner sits between Grok's spinner and its composer, so the
    // status is not the row above the editor.
    if harness == Harness::Grok {
        return grok_lines(screen)
            .iter()
            .any(|line| working_line(Harness::Grok, line));
    }
    let rows = lines(screen);
    if harness == Harness::Pi {
        return pi_editor(&rows).unwrap_or(false);
    }
    // Antigravity says so in its footer, under the composer's closing rule.
    // A narrow pane may put the footer's right-hand label on a row of its own.
    if harness == Harness::Antigravity {
        let footer = rows
            .iter()
            .rposition(|line| plain_rule(line))
            .map_or(0, |i| i + 1);
        return rows[footer..]
            .iter()
            .any(|line| working_line(Harness::Antigravity, line));
    }
    if harness == Harness::Freehand {
        return freehand_working(&rows);
    }
    let editor = prompt_row(harness, &rows);
    let status = editor.and_then(|row| status_above(&rows, row)).or_else(|| {
        rows.iter()
            .rev()
            .find(|row| !row.trim().is_empty())
            .map(String::as_str)
    });
    status.is_some_and(|line| working_line(harness, line))
        || editor.is_some_and(|row| footer_busy(harness, &rows, row))
}
fn working_line(harness: Harness, line: &str) -> bool {
    let line = line.trim_start();
    match harness {
        // `• Working (8s • esc to interrupt)`, or since 0.170 without the
        // leading bullet.
        Harness::Codex => line
            .split_once(" (")
            .is_some_and(|(_, detail)| detail.contains(" • esc to interrupt)")),
        Harness::Claude => {
            // Off macOS the spinner's `✳` frame is a plain `*`.
            let spinner = line.starts_with(['·', '✶', '✢', '✻', '✽', '✳', '*', '✱', '✦', '✧', '⎿']);
            spinner
                && (line.contains("esc to interrupt")
                    || line.split('…').skip(1).any(|tail| {
                        tail.trim_start().strip_prefix('(').is_some_and(|s| {
                            let n = s.bytes().take_while(u8::is_ascii_digit).count();
                            n > 0 && matches!(s.as_bytes().get(n), Some(b's' | b'm' | b'h'))
                        })
                    }))
        }
        Harness::Pi => {
            (line.starts_with('⠋') || line.starts_with('•'))
                && [
                    "esc to cancel",
                    "esc to interrupt",
                    "escape to cancel",
                    "escape to interrupt",
                ]
                .iter()
                .any(|s| line.contains(s))
        }
        Harness::Grok => line.contains("Waiting for response") || line.contains("Ctrl+c:cancel"),
        Harness::Antigravity => line.starts_with("esc to cancel"),
        // `● Thinking…  1s · esc to interrupt`, the status over the composer.
        Harness::Freehand => line.starts_with('●') && line.contains("esc to interrupt"),
    }
}
fn plain_rule(line: &str) -> bool {
    let line = line.trim();
    let suffix = line.trim_start_matches('─');
    if suffix.len() == line.len() {
        return false;
    }
    if suffix.is_empty() {
        return true;
    }
    let Some(rest) = suffix
        .strip_prefix(" ↑ ")
        .or_else(|| suffix.strip_prefix(" ↓ "))
    else {
        return false;
    };
    let count = rest.bytes().take_while(u8::is_ascii_digit).count();
    count > 0
        && rest[count..]
            .strip_prefix(" more ")
            .is_some_and(|s| s.chars().all(|c| c == '─'))
}
fn pi_editor(lines: &[String]) -> Option<bool> {
    let bottom = lines.iter().rposition(|line| plain_rule(line))?;
    let top = (0..bottom).rev().find(|&i| {
        let s = lines[i].trim();
        s.starts_with('─') && s.ends_with('─')
    })?;
    Some(
        !plain_rule(&lines[top])
            || status_above(lines, top).is_some_and(|s| working_line(Harness::Pi, s)),
    )
}

/// Grok's screen without its sidebar: fullscreen lists past chats left of a
/// `│` that runs from the top row to the bottom one, which no box's edge does.
fn grok_lines(screen: &Screen) -> Vec<String> {
    let columns = screen.rows.iter().map(Vec::len).min().unwrap_or(0);
    let divider =
        (1..columns).find(|&column| screen.rows.iter().all(|row| row[column].text == "│"));
    lines_from(screen, divider.map_or(0, |column| column + 1))
}

/// Grok's composer. Fullscreen draws it as the last boxed `❯` row
/// (`│ ❯`); history draws the same glyph in the first cell, so there an
/// unboxed `❯` is never the composer. Minimal mode (`[ui] screen_mode`)
/// draws it unboxed, its other rows indented under it, right above the
/// status row (`Grok 4.7 (low) · always-approve · 0 / 256k`), which is the
/// last row on screen; the last unboxed `❯` above that row is the composer.
fn grok_editor_row(rows: &[String]) -> Option<usize> {
    let boxed = rows.iter().rposition(|line| {
        let line = line.trim();
        line.starts_with('│') && line.contains('❯')
    });
    boxed.or_else(|| {
        let status = rows.iter().rposition(|line| !line.trim().is_empty())?;
        if !grok_minimal_status(&rows[status]) {
            return None;
        }
        let editor = status.checked_sub(1)?;
        let top = rows[..=editor]
            .iter()
            .rposition(|line| !line.is_empty() && !line.starts_with("  "))?;
        rows[top].starts_with('❯').then_some(top)
    })
}

/// Minimal mode's status row: the model, whatever its name, then
/// `·`-separated the mode and the context used (`0 / 256k`).
fn grok_minimal_status(line: &str) -> bool {
    let is_count = |s: &str| s.starts_with(|c: char| c.is_ascii_digit());
    line.split(" · ").skip(1).any(|part| {
        (part.split_once(" / ")).is_some_and(|(used, of)| is_count(used) && is_count(of))
    })
}

fn box_drawing(c: char) -> bool {
    matches!(
        c,
        '│' | '┃'
            | '╭'
            | '╮'
            | '╯'
            | '╰'
            | '─'
            | '━'
            | '┌'
            | '┐'
            | '└'
            | '┘'
            | '├'
            | '┤'
            | '┬'
            | '┴'
            | '┼'
    )
}

fn grok_input(rows: &[String]) -> Option<String> {
    let start = grok_editor_row(rows)?;
    let line = &rows[start];
    let at = line.rfind('❯')?;
    let mut text: String = line[at + '❯'.len_utf8()..]
        .chars()
        .filter(|c| !box_drawing(*c))
        .collect();
    for line in rows.iter().skip(start + 1) {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || grok_minimal_status(line)
            || trimmed.starts_with('╰')
            || trimmed.starts_with('└')
            || trimmed.starts_with('─')
        {
            break;
        }
        text.extend(trimmed.chars().filter(|c| !box_drawing(*c)));
    }
    Some(rendered(&text))
}

/// Antigravity's composer: a `>` row between two rules, its wrapped rows
/// indented under it, and only the footer below. History draws the same
/// `>` under a rule, so the composer is the one whose closing rule is the
/// last on screen. Returns the `>` row and the closing rule.
fn antigravity_editor(rows: &[String]) -> Option<(usize, usize)> {
    let last_rule = rows.iter().rposition(|line| plain_rule(line))?;
    let top = rows[..last_rule].iter().rposition(|line| {
        let line = line.trim_start();
        line == ">" || line.starts_with("> ")
    })?;
    (top > 0
        && plain_rule(&rows[top - 1])
        && rows[top + 1..last_rule]
            .iter()
            .all(|line| line.starts_with("  ")))
    .then_some((top, last_rule))
}

/// Freehand's composer: a `›` row right under a rule, its wrapped rows
/// under it, closed by the last rule on screen; only the footer is below.
/// History draws a user's message with the same `›`, but never between
/// rules. Returns the `›` row and the closing rule.
fn freehand_editor(rows: &[String]) -> Option<(usize, usize)> {
    let close = rows.iter().rposition(|line| plain_rule(line))?;
    let open = rows[..close].iter().rposition(|line| plain_rule(line))?;
    (open + 1 < close && rows[open + 1].starts_with('›')).then_some((open + 1, close))
}

/// Freehand runs a turn while its footer says Enter queues a message, or
/// its status a few rows over the composer (a running command's rows may
/// hang under it) says Esc interrupts.
fn freehand_working(rows: &[String]) -> bool {
    let Some((top, close)) = freehand_editor(rows) else {
        return false;
    };
    rows[close + 1..]
        .iter()
        .any(|line| line.contains("enter queues a message"))
        || rows[top.saturating_sub(7)..top]
            .iter()
            .any(|line| working_line(Harness::Freehand, line))
}

/// What Freehand's composer shows while empty: idle, and during a turn.
const FREEHAND_PLACEHOLDERS: &[&str] = &[
    "Ask anything · / commands · @ files",
    "Write to the model; it reads this before its next step",
];

/// The composer's text, its placeholder not counted.
fn freehand_input(rows: &[String]) -> Option<String> {
    let (top, close) = freehand_editor(rows)?;
    let first = rows[top].strip_prefix('›')?;
    if FREEHAND_PLACEHOLDERS.contains(&first.trim()) && top + 1 == close {
        return Some(String::new());
    }
    let mut text = first.to_owned();
    for line in &rows[top + 1..close] {
        text.push_str(line);
    }
    Some(rendered(&text))
}

/// The composer's text. Its placeholder (`Auto mode: …`) is drawn in grey,
/// colour 8, and is not text.
fn antigravity_input(screen: &Screen, rows: &[String]) -> Option<String> {
    let (top, bottom) = antigravity_editor(rows)?;
    let mut text = String::new();
    for (index, cells) in screen.rows[top..bottom].iter().enumerate() {
        let mut cells = cells.iter().filter(|cell| cell.width != 0);
        if index == 0 {
            cells.find(|cell| cell.text == ">")?;
        }
        for cell in cells {
            if !cell.dim && cell.foreground != crate::screen::Color::Idx(8) {
                text.push_str(&cell.text);
            }
        }
    }
    Some(rendered(&text))
}

/// Text in the active editor, with wrapping and placeholder whitespace
/// removed. `None` means the cursor is not known to be in an editor.
/// Callers must also check `ready` before pasting or submitting text.
pub fn input(harness: Harness, screen: &Screen) -> Option<String> {
    if harness == Harness::Grok {
        return grok_input(&grok_lines(screen));
    }
    let rows = lines(screen);
    if harness == Harness::Antigravity {
        return antigravity_input(screen, &rows);
    }
    if harness == Harness::Freehand {
        return freehand_input(&rows);
    }
    if harness == Harness::Pi {
        let bottom = rows.iter().rposition(|line| plain_rule(line))?;
        let top = (0..bottom).rev().find(|&i| {
            let line = rows[i].trim();
            line.starts_with('─') && line.ends_with('─')
        })?;
        return Some(rendered(&rows[top + 1..bottom].join("")));
    }
    if !screen.cursor.visible {
        return None;
    }
    let cursor = usize::from(screen.cursor.row);
    if cursor >= screen.rows.len() {
        return None;
    }
    let glyph = match harness {
        Harness::Claude => "❯",
        Harness::Codex => "›",
        Harness::Pi | Harness::Grok | Harness::Antigravity | Harness::Freehand => unreachable!(),
    };
    for top in (0..=cursor).rev() {
        let row = &screen.rows[top];
        if row.first().is_some_and(|cell| cell.text == glyph) {
            let mut text = String::new();
            for (index, cells) in screen.rows[top..=cursor].iter().enumerate() {
                for cell in cells.iter().skip(usize::from(index == 0)) {
                    if !cell.dim && cell.width != 0 {
                        text.push_str(&cell.text);
                    }
                }
            }
            return Some(rendered(&text));
        }
        let line = rows[top].trim();
        if line.is_empty() || line.chars().all(|c| c == '─' || c == '━') {
            return None;
        }
    }
    None
}

/// Normalize a pasted pointer and its wrapped rendering the same way.
pub fn rendered(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && !('\u{2800}'..='\u{28ff}').contains(c))
        .collect()
}

/// Whether the composer holds something the user has written and not sent.
/// A grey suggestion or placeholder is nothing written; the shell mode that
/// `!` opens is, even empty, since Enter would run what is pasted there.
/// False where no composer shows.
pub fn drafted(harness: Harness, screen: &Screen) -> bool {
    let first = |row: usize| {
        let cell = screen.rows[row].first();
        cell.map_or("", |cell| cell.text.as_str())
    };
    let composer = match harness {
        Harness::Claude => claude_composer(screen, first),
        // Codex draws its composer between rules, on a fill or bare, by what
        // it knows of the terminal's colours, but always keeps the cursor in
        // it, and hides that in a menu.
        Harness::Codex => {
            let cursor = usize::from(screen.cursor.row);
            (screen.cursor.visible && cursor < screen.rows.len())
                .then(|| {
                    (0..=cursor)
                        .rev()
                        .find(|&row| ["›", "!"].contains(&first(row)))
                })
                .flatten()
                .map(|top| top..cursor + 1)
        }
        Harness::Pi | Harness::Grok | Harness::Antigravity | Harness::Freehand => {
            return input(harness, screen).is_some_and(|text| !text.is_empty());
        }
    };
    composer.is_some_and(|composer| {
        first(composer.start) == "!"
            || (screen.rows[composer].iter().enumerate()).any(|(row, cells)| {
                (cells.iter().skip(usize::from(row == 0)))
                    .any(|cell| !cell.dim && !cell.text.trim().is_empty())
            })
    })
}

/// The rows of Claude Code's composer: from its prompt, right under a rule
/// that may end in the session's name, to the last rule on screen. It draws a
/// draft whole, so the start of one taller than the pane is off the screen:
/// then every row above the last rule is the draft's, and the cursor is in it.
/// The transcript (Ctrl+O) ends in a rule too, and hides the cursor.
fn claude_composer<'a>(
    screen: &Screen,
    first: impl Fn(usize) -> &'a str,
) -> Option<std::ops::Range<usize>> {
    let close = lines(screen).iter().rposition(|line| rule(line))?;
    let top = (1..close)
        .rev()
        .find(|&row| ["❯", "!"].contains(&first(row)) && first(row - 1) == "─");
    let fills_the_pane = || {
        screen.cursor.visible
            && usize::from(screen.cursor.row) < close
            && ["❯", "!", " ", ""].contains(&first(0))
            && (1..close).all(|row| first(row).trim().is_empty())
    };
    top.or_else(|| fills_the_pane().then_some(0))
        .map(|top| top..close)
}

/// Whether a pointer can be pasted without overwriting a user's input.
pub fn input_clear(harness: Harness, screen: &Screen) -> bool {
    if !ready(harness, screen) || input(harness, screen).as_deref() != Some("") {
        return false;
    }
    matches!(
        harness,
        Harness::Pi | Harness::Grok | Harness::Antigravity | Harness::Freehand
    ) || screen.cursor.column == 2
}
/// Whether a ready input is visible, even when it contains user text.
pub fn ready(harness: Harness, screen: &Screen) -> bool {
    let rows = lines(screen);
    if harness == Harness::Pi {
        return pi_editor(&rows).is_some_and(|busy| !busy);
    }
    if harness == Harness::Grok {
        return grok_editor_row(&grok_lines(screen)).is_some() && !working(harness, screen);
    }
    if harness == Harness::Antigravity {
        return antigravity_editor(&rows).is_some() && !working(harness, screen);
    }
    if harness == Harness::Freehand {
        return freehand_editor(&rows).is_some() && !freehand_working(&rows);
    }
    let Some(prompt) = prompt_row(harness, &rows) else {
        return false;
    };
    if status_above(&rows, prompt).is_some_and(|line| working_line(harness, line))
        || footer_busy(harness, &rows, prompt)
    {
        return false;
    }
    // The prompt and its immediate surroundings, not old conversation text,
    // determine whether startup or a trust menu is still active.
    let start = prompt.saturating_sub(3);
    let end = (prompt + 4).min(rows.len());
    let area = rows[start..end].join("\n");
    match harness {
        Harness::Codex => ![
            "loading",
            "Do you trust",
            "Yes, continue",
            "Trust this folder?",
            "1. Trust and continue",
        ]
        .iter()
        .any(|s| area.contains(s)),
        Harness::Claude => !["Quick safety check", "Yes, I trust this folder"]
            .iter()
            .any(|s| area.contains(s)),
        Harness::Pi | Harness::Grok | Harness::Antigravity | Harness::Freehand => unreachable!(),
    }
}
/// Recognizes a first-use dialog. The caller must also ensure that no brief
/// was sent and that the cursor is outside the input editor before answering.
pub fn trust_dialog(harness: Harness, screen: &Screen) -> bool {
    let rows = lines(screen);
    // A quoted dialog in scrollback must never cause a key in an editor.
    let cursor = usize::from(screen.cursor.row);
    if screen.cursor.visible
        && rows.iter().enumerate().any(|(i, line)| {
            let line = line.trim_start();
            let prompt = line.strip_prefix('❯').or_else(|| line.strip_prefix('›'));
            i <= cursor
                && prompt.is_some_and(|rest| {
                    let rest = rest.trim_start();
                    !rest.starts_with(|c: char| c.is_ascii_digit())
                        && !rest.starts_with("Yes, I trust")
                        && !rest.starts_with("No, exit")
                })
        })
    {
        return false;
    }
    let text = rows.join("\n");
    match harness {
        Harness::Claude => text.contains("Yes, I trust this folder"),
        Harness::Codex => {
            text.contains("Do you trust the contents of this directory?")
                && text.contains("1. Yes, continue")
                || text.contains("Trust this folder?") && text.contains("1. Trust and continue")
        }
        Harness::Grok => {
            grok_editor_row(&grok_lines(screen)).is_none()
                && text.contains("Do you trust the contents of this directory?")
                && text.contains("Yes, proceed")
        }
        Harness::Antigravity => {
            antigravity_editor(&rows).is_none()
                && text.contains("Do you trust the contents of this project?")
                && text.contains("Yes, I trust this folder")
        }
        Harness::Freehand => {
            freehand_editor(&rows).is_none()
                && text.contains("Do you trust the files in this folder?")
                && text.contains("Yes, I trust this folder")
        }
        Harness::Pi => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn screen(text: &str) -> Screen {
        let mut p = vt100::Parser::new(24_u16.try_into().unwrap(), 120_u16.try_into().unwrap(), 0);
        p.process(text.replace('\n', "\r\n").as_bytes());
        Screen::from_vt(p.screen())
    }
    #[test]
    fn input_reads_only_the_active_editor_and_ignores_dim_placeholders() {
        let empty = screen("› \x1b[2mAsk anything\x1b[22m\x1b[1;3H");
        assert_eq!(input(Harness::Codex, &empty).as_deref(), Some(""));
        assert!(input_clear(Harness::Codex, &empty));
        let misplaced = screen("› \x1b[2mAsk anything\x1b[22m\x1b[1;4H");
        assert!(!input_clear(Harness::Codex, &misplaced));
        let typed = screen("› /tmp/a brief\r\n  continued");
        assert_eq!(
            input(Harness::Codex, &typed).as_deref(),
            Some("/tmp/abriefcontinued")
        );
        assert_eq!(
            input(Harness::Codex, &screen("› old\n\nTrust this folder?")),
            None
        );
        let pi = screen("answer\n────────\n user text\n────────\n/work");
        assert_eq!(input(Harness::Pi, &pi).as_deref(), Some("usertext"));
    }
    #[test]
    fn ready_and_working_follow_native_panes() {
        assert!(ready(Harness::Claude, &screen("Claude Code\n❯ ")));
        assert!(ready(Harness::Codex, &screen("OpenAI Codex\n› ")));
        assert!(!ready(
            Harness::Claude,
            &screen("Claude Code\n✶ Puzzling… (4s · tokens)\n❯ ")
        ));
        assert!(working(
            Harness::Claude,
            &screen("✶ Puzzling… (4s · tokens)")
        ));
        assert!(!working(Harness::Codex, &screen("Summarised… (3s read)")));
        assert!(ready(
            Harness::Pi,
            &screen("answer\n────────\n\n────────\n/work")
        ));
        let busy = screen("answer\n── Working ──\n\n────────\n/work");
        assert!(!ready(Harness::Pi, &busy));
        assert!(working(Harness::Pi, &busy));
    }
    /// A screen captured from a real pane, in `tests/fixtures/waiting`.
    fn fixture(name: &str) -> Screen {
        rendered_rows(&fixture_text(name))
    }
    fn fixture_text(name: &str) -> String {
        let path = format!(
            "{}/tests/fixtures/waiting/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
    }
    /// One screen row per line, 240 columns wide.
    fn rendered_rows(text: &str) -> Screen {
        let rows = text.lines().count() as u16;
        let mut p = vt100::Parser::new(rows.try_into().unwrap(), 240_u16.try_into().unwrap(), 0);
        p.process(text.trim_end_matches('\n').replace('\n', "\r\n").as_bytes());
        Screen::from_vt(p.screen())
    }
    #[test]
    fn agents_mid_turn_are_working() {
        // Claude Code's `·` spinner frame, 8 minutes into a turn.
        let claude = fixture("claude-working.txt");
        assert!(working(Harness::Claude, &claude));
        assert!(!ready(Harness::Claude, &claude));
        // Codex 0.170: no bullet before Working, and a tip under it.
        let codex = fixture("codex-working.txt");
        assert!(working(Harness::Codex, &codex));
        assert!(!ready(Harness::Codex, &codex));
    }
    /// ahjo-nr47: a send submitted what the user had half written.
    #[test]
    fn a_draft_is_told_from_an_empty_composer_and_a_grey_suggestion() {
        for (name, harness, is_drafted) in [
            ("claude-named.txt", Harness::Claude, false),
            ("claude-suggested.txt", Harness::Claude, false),
            ("claude-agents.txt", Harness::Claude, false),
            ("claude-typed.txt", Harness::Claude, true),
            ("claude-paragraphs.txt", Harness::Claude, true),
            ("claude-shell-mode.txt", Harness::Claude, true),
            ("claude-tall.txt", Harness::Claude, true),
            ("claude-tall-cursor-above.txt", Harness::Claude, true),
            ("claude-tall-wrapped.txt", Harness::Claude, true),
            ("claude-tall-by-a-row.txt", Harness::Claude, true),
            ("codex-empty.txt", Harness::Codex, false),
            ("codex-typed.txt", Harness::Codex, true),
            ("codex-paragraphs.txt", Harness::Codex, true),
            ("codex-shell-mode.txt", Harness::Codex, true),
            ("codex-filled-empty.txt", Harness::Codex, false),
            ("codex-filled-typed.txt", Harness::Codex, true),
            ("codex-filled-paragraphs.txt", Harness::Codex, true),
            ("codex-filled-shell-mode.txt", Harness::Codex, true),
            ("codex-bare-empty.txt", Harness::Codex, false),
            ("codex-bare-typed.txt", Harness::Codex, true),
            ("codex-background-wait.txt", Harness::Codex, false),
            ("pi-empty.txt", Harness::Pi, false),
            ("pi-typed.txt", Harness::Pi, true),
            ("grok-minimal-empty.txt", Harness::Grok, false),
            ("grok-minimal-typed.txt", Harness::Grok, true),
            ("antigravity-fresh.txt", Harness::Antigravity, false),
            ("freehand-idle.txt", Harness::Freehand, false),
            ("freehand-typed.txt", Harness::Freehand, true),
        ] {
            assert_eq!(drafted(harness, &fixture(name)), is_drafted, "{name}");
        }
    }
    /// ahjo-88tt.35: what looks like a draft taller than its pane and is none.
    #[test]
    fn a_rule_under_indented_rows_is_not_always_a_tall_draft() {
        let output = "  a tool's output\n  and more\n─────\n";
        for (what, text) in [
            (
                "an empty composer at the top of a small pane",
                "❯ \n─────\n  footer\x1b[1;3H".to_owned(),
            ),
            (
                "the transcript, which hides the cursor",
                format!("{output}  Showing detailed transcript\x1b[?25l\x1b[1;1H"),
            ),
            (
                "a question under the rule",
                format!("{output}  Proceed?\n  Yes"),
            ),
            (
                "a reply over the rule",
                "● A reply\n  in two rows\n─────\n\x1b[2;3H".to_owned(),
            ),
        ] {
            assert!(!drafted(Harness::Claude, &screen(&text)), "{what}");
        }
    }
    /// `claude-agents.txt` with its rows changed.
    fn claude_agents(change: impl Fn(&mut Vec<String>)) -> Screen {
        let mut rows: Vec<String> = fixture_text("claude-agents.txt")
            .lines()
            .map(str::to_owned)
            .collect();
        change(&mut rows);
        rendered_rows(&rows.join("\n"))
    }
    #[test]
    fn claude_is_working_whatever_it_draws_under_its_footer() {
        // Captured mid-turn with three background agents listed under the
        // footer, eight rows below the editor (ahjo-xb6).
        let captured = fixture("claude-agents.txt");
        assert!(working(Harness::Claude, &captured));
        assert!(!ready(Harness::Claude, &captured));
        // Off macOS one spinner frame in six is a plain `*`; the status
        // row alone says so, the footer not.
        let star = claude_agents(|rows| {
            for row in rows.iter_mut() {
                *row = row
                    .replace("✶ Herding", "* Herding")
                    .replace(" · esc to interrupt · …", "");
            }
        });
        assert!(working(Harness::Claude, &star));
        assert!(!ready(Harness::Claude, &star));
        // The footer says so even before the status row shows a time.
        let quiet = claude_agents(|rows| {
            let status = rows.iter().position(|r| r.contains("Herding")).unwrap();
            rows[status] = "✶ Herding…".into();
        });
        assert!(working(Harness::Claude, &quiet));
        assert!(!ready(Harness::Claude, &quiet));
        // The turn over: no status, the footer without `esc to interrupt`,
        // the agents still listed. Idle and ready.
        let over = claude_agents(|rows| {
            rows.retain(|r| !r.contains("Herding"));
            for row in rows.iter_mut() {
                *row = row.replace(" · esc to interrupt · …", " · ↓ to manage");
            }
        });
        assert!(!working(Harness::Claude, &over));
        assert!(ready(Harness::Claude, &over));
        // A working Claude pane quoted in history, its editor between
        // rules, is not the editor when the screen ends in a menu.
        let quoted = claude_agents(|rows| {
            rows.extend(
                [
                    "",
                    "Do you want to proceed?",
                    "❯ 1. Yes",
                    "  2. No",
                    "",
                    "Esc to cancel",
                ]
                .map(str::to_owned),
            );
        });
        assert!(!working(Harness::Claude, &quoted));
    }
    /// `codex-background-wait.txt` with its rows changed, the cursor kept
    /// in the editor as Codex keeps it.
    fn background_wait(change: impl Fn(&mut Vec<String>)) -> Screen {
        let text = fixture_text("codex-background-wait.txt");
        let (rows, _cursor) = text.trim_end().rsplit_once("\x1b[").unwrap();
        let mut rows: Vec<String> = rows.lines().map(str::to_owned).collect();
        change(&mut rows);
        let editor = rows.iter().position(|r| r.starts_with('›')).unwrap() + 1;
        rendered_rows(&format!("{}\x1b[{editor};3H", rows.join("\n")))
    }
    #[test]
    fn codex_waiting_on_a_background_terminal_is_working() {
        // Captured: the command preview and the tip hang under the status.
        let captured = fixture("codex-background-wait.txt");
        assert!(working(Harness::Codex, &captured));
        assert!(!ready(Harness::Codex, &captured));
        assert!(!input_clear(Harness::Codex, &captured));
        // One more row under the status does not push it out of reach.
        let more = background_wait(|rows| {
            let at = rows.iter().position(|r| r.contains("└ export")).unwrap();
            rows.insert(at + 1, "  └ cargo nextest run -p ahjo-term".into());
        });
        assert!(working(Harness::Codex, &more));
        assert!(!input_clear(Harness::Codex, &more));
        // The turn over, the rows left under no status: the seat is idle.
        let ended = background_wait(|rows| rows.retain(|r| !r.starts_with("Waiting for")));
        assert!(!working(Harness::Codex, &ended));
        assert!(ready(Harness::Codex, &ended));
        assert!(input_clear(Harness::Codex, &ended));
    }
    #[test]
    fn trust_dialog_is_not_quoted_text_above_user_input() {
        let dialog = "Trust this folder?\n› 1. Trust and continue\n  2. Cancel";
        assert!(trust_dialog(Harness::Codex, &screen(dialog)));
        assert!(!trust_dialog(
            Harness::Codex,
            &screen(&format!("{dialog}\n\n› typing here"))
        ));
    }
    #[test]
    fn reused_seats_are_ready_after_the_banner_scrolls_out() {
        for (harness, prompt) in [(Harness::Claude, "❯ draft"), (Harness::Codex, "› draft")] {
            let content = format!(
                "{}\n{prompt}\nmodel status",
                (0..30)
                    .map(|i| format!("output {i}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
            let screen = screen(&content);
            assert!(ready(harness, &screen), "{harness:?}");
            assert!(!working(harness, &screen), "{harness:?}");
        }
    }
    #[test]
    fn stale_or_quoted_working_text_does_not_hide_the_idle_prompt() {
        for (harness, prompt, stale) in [
            (Harness::Claude, "❯", "✶ Puzzling… (4s · tokens)"),
            (Harness::Codex, "›", "• Working (8s • esc to interrupt)"),
        ] {
            let s = screen(&format!(
                "{stale}\n• The manual quotes esc to interrupt.\n{prompt}\nmodel status"
            ));
            assert!(!working(harness, &s), "{harness:?}");
            assert!(ready(harness, &s), "{harness:?}");
            let active = screen(&format!("old answer\n{stale}\n{prompt}\nmodel status"));
            assert!(working(harness, &active), "{harness:?}");
            assert!(!ready(harness, &active), "{harness:?}");
            let distant = screen(&format!("{stale}\n\n\n\n\n\n{prompt}\nmodel status"));
            assert!(!working(harness, &distant), "{harness:?}");
            assert!(ready(harness, &distant), "{harness:?}");
        }
        let pi = screen("The manual quotes escape to cancel.\n────────\n\n────────\n/work");
        assert!(!working(Harness::Pi, &pi));
        assert!(ready(Harness::Pi, &pi));
    }

    #[test]
    fn freehand_is_ready_at_its_composer_and_working_while_a_turn_runs() {
        // Freehand 0.1.5, captured with `capture-pane -p -e` at 120x40.
        let idle = fixture("freehand-idle.txt");
        assert!(ready(Harness::Freehand, &idle));
        assert!(!working(Harness::Freehand, &idle));
        // The grey `Ask anything` placeholder is not user text; the user's
        // message quoted in history (` › Run sleep 8 …`) is not the composer.
        assert_eq!(input(Harness::Freehand, &idle).as_deref(), Some(""));
        assert!(input_clear(Harness::Freehand, &idle));
        assert!(!trust_dialog(Harness::Freehand, &idle));
        let typed = fixture("freehand-typed.txt");
        assert!(ready(Harness::Freehand, &typed));
        assert_eq!(
            input(Harness::Freehand, &typed),
            Some(rendered(
                "Run sleep 8 with bash, then reply with the first line of BRIEF.md and the line TUI-DONE."
            ))
        );
        assert!(!input_clear(Harness::Freehand, &typed));
        // Thinking, and running a command whose row hangs under the status.
        for name in ["freehand-thinking.txt", "freehand-working.txt"] {
            let busy = fixture(name);
            assert!(working(Harness::Freehand, &busy), "{name}");
            assert!(!ready(Harness::Freehand, &busy), "{name}");
            assert!(!input_clear(Harness::Freehand, &busy), "{name}");
        }
        let trust = fixture("freehand-trust.txt");
        assert!(trust_dialog(Harness::Freehand, &trust));
        assert!(!ready(Harness::Freehand, &trust));
        assert_eq!(input(Harness::Freehand, &trust), None);
    }

    #[test]
    fn antigravity_is_ready_at_its_composer_and_working_while_a_turn_runs() {
        // Antigravity CLI 1.5.21, captured with `capture-pane -p -e`.
        let idle = fixture("antigravity-idle.txt");
        assert!(ready(Harness::Antigravity, &idle));
        assert!(!working(Harness::Antigravity, &idle));
        assert_eq!(input(Harness::Antigravity, &idle).as_deref(), Some(""));
        assert!(input_clear(Harness::Antigravity, &idle));
        // A new conversation: the grey placeholder is not user text.
        let fresh = fixture("antigravity-fresh.txt");
        assert!(ready(Harness::Antigravity, &fresh));
        assert_eq!(input(Harness::Antigravity, &fresh).as_deref(), Some(""));
        let busy = fixture("antigravity-working.txt");
        assert!(working(Harness::Antigravity, &busy));
        assert!(!ready(Harness::Antigravity, &busy));
        assert!(!input_clear(Harness::Antigravity, &busy));
        // A narrow pane: the model label below the hint is not the status.
        let rule = "─".repeat(40);
        let narrow = screen(&format!(
            "{rule}\n>\n{rule}\nesc to cancel\nauto · Gemini 4 Hydrogen · low"
        ));
        assert!(working(Harness::Antigravity, &narrow));
        assert!(!ready(Harness::Antigravity, &narrow));
        let trust = fixture("antigravity-trust.txt");
        assert!(trust_dialog(Harness::Antigravity, &trust));
        assert!(!ready(Harness::Antigravity, &trust));
        assert_eq!(input(Harness::Antigravity, &trust), None);
        assert!(!trust_dialog(Harness::Antigravity, &idle));
        // Typed text, wrapped under the `>`; a prompt in history above it
        // is not the composer.
        let rule = "─".repeat(40);
        let typed = screen(&format!(
            "{rule}\n> old prompt\n  answer\n{rule}\n> hello world\n  again\n{rule}\n  auto"
        ));
        assert_eq!(
            input(Harness::Antigravity, &typed).as_deref(),
            Some("helloworldagain")
        );
    }

    #[test]
    fn grok_is_ready_at_its_boxed_composer_and_working_while_a_turn_runs() {
        let idle = screen(
            "❯ old prompt\n╭box\n│ ❯\n╰ Grok 4.7 (low) · always-approve\nShift+Tab:mode │ Ctrl+x:shortcuts",
        );
        assert_eq!(input(Harness::Grok, &idle).as_deref(), Some(""));
        assert!(ready(Harness::Grok, &idle));
        assert!(input_clear(Harness::Grok, &idle));
        assert!(!working(Harness::Grok, &idle));
        let typed = screen("│ ❯ pong │\n╰");
        assert_eq!(input(Harness::Grok, &typed).as_deref(), Some("pong"));
        let wrapped = screen("│ ❯ hello\n│ world\n╰");
        assert_eq!(
            input(Harness::Grok, &wrapped).as_deref(),
            Some("helloworld")
        );
        let busy = screen("❯ old prompt\n⠧ Waiting for response… 0.9s\n│ ❯\nCtrl+c:cancel");
        assert!(working(Harness::Grok, &busy));
        assert!(!ready(Harness::Grok, &busy));
        assert!(!input_clear(Harness::Grok, &busy));
        let dialog = screen(
            "Do you trust the contents of this directory?\n/tmp/work\nYes, proceed                 y\nNo, quit                     n",
        );
        assert!(trust_dialog(Harness::Grok, &dialog));
        assert_eq!(input(Harness::Grok, &dialog), None);
        assert!(!ready(Harness::Grok, &dialog));
        let quoted = screen("Do you trust the contents of this directory?\nYes, proceed\n│ ❯\n");
        assert!(!trust_dialog(Harness::Grok, &quoted));
        // History draws `❯` in the first cell; it is not a composer to paste in.
        let over_history = screen(
            "❯ old prompt\nDo you trust the contents of this directory?\nYes, proceed\nNo, quit",
        );
        assert!(!ready(Harness::Grok, &over_history));
    }

    /// Screens from Grok 2.0.25 in fullscreen, narrowed, with made-up past
    /// chats in the sidebar.
    #[test]
    fn grok_is_read_beside_its_sidebar() {
        let beside = |side: [&str; 6], rows: [&str; 6]| {
            let rows = side.iter().zip(rows);
            let rows = rows.map(|(side, row)| format!("{side}\x1b[15G│{row}"));
            rendered_rows(&rows.collect::<Vec<_>>().join("\n"))
        };
        let top = "  ╭──────────────────────────────────────────╮";
        let foot = "  ╰──────── Grok 4.7 (low) · always-approve ─╯";
        let idle = [
            "     ❯ old prompt                    10:26 PM",
            top,
            "  │ ❯                                        │",
            foot,
            "",
            "  Shift+Tab:mode  │  Ctrl+x:shortcuts",
        ];
        let chats = ["  More", " ◇ 漢字 chat 2d", "", " ◇ ❯ a chat", "", ""];
        for side in [[""; 6], chats] {
            let screen = beside(side, idle);
            assert_eq!(input(Harness::Grok, &screen).as_deref(), Some(""));
            assert!(ready(Harness::Grok, &screen));
            assert!(input_clear(Harness::Grok, &screen));
        }
        // A past chat's title stands beside the composer.
        let title = ["", "", " ◇ a chat  2d", " ◇ more", "", ""];
        let typed = [
            top,
            "  │ ❯ word word                              │",
            "  │   again                                  │",
            foot,
            "",
            "  restart ▾  Local ▾",
        ];
        assert_eq!(
            input(Harness::Grok, &beside(title, typed)).as_deref(),
            Some("wordwordagain")
        );
        let busy = [
            "   ⠙ Waiting for response… 1.9s",
            top,
            "  │ ❯                                        │",
            foot,
            "",
            "  Shift+Tab:mode  │  Ctrl+c:cancel  │  Ctrl+x:shortcuts",
        ];
        assert!(working(Harness::Grok, &beside(title, busy)));
        assert!(!ready(Harness::Grok, &beside(title, busy)));
    }

    /// Screens from Grok 2.0.21 with `[ui] screen_mode = "minimal"` (ahjo-1x2k).
    #[test]
    fn grok_is_ready_at_its_minimal_composer_above_the_status_row() {
        let status = "Grok 4.7 (low) · always-approve · 20k / 256k (8%) · ctrl+o transcript";
        let idle = screen(&format!(
            "╰──╯\nSwitched to Grok 4.7 (low effort)\n❯ hello\nHello.\nWorked for 5.9s\nminimal · /help\n❯\n{status}\n\n"
        ));
        assert_eq!(input(Harness::Grok, &idle).as_deref(), Some(""));
        assert!(ready(Harness::Grok, &idle));
        assert!(input_clear(Harness::Grok, &idle));
        let wrapped = screen(&format!("❯ hello\n❯ word word\n  word word\n{status}"));
        assert_eq!(
            input(Harness::Grok, &wrapped).as_deref(),
            Some("wordwordwordword")
        );
        let busy = screen(&format!(
            "❯ hello\n⠧ Waiting for response… 1.5s       1.5s\n❯\n{status}"
        ));
        assert!(working(Harness::Grok, &busy));
        assert!(!ready(Harness::Grok, &busy));
        // History's `❯` over output that does not end at the status row.
        let history = screen(&format!("❯ hello\nHello.\n{status}"));
        assert!(!ready(Harness::Grok, &history));
        let no_status = screen("❯ hello\nHello.\n❯");
        assert!(!ready(Harness::Grok, &no_status));
        let dialog = screen("Do you trust the contents of this directory?\nYes, proceed\nNo, quit");
        assert!(trust_dialog(Harness::Grok, &dialog));
    }
}
