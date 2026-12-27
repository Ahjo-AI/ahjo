//! File viewer state and decoding rules.
use crate::store::{format, kinds, zoom};
use ahjo_app_kit::widgets::markdown::{self, Block};
use ahjo_app_kit::widgets::merge::{self, Merge};
use ahjo_app_kit::widgets::syntax;
use gpui::{ImageFormat, RenderImage};
use sha2::{Digest, Sha256};
use std::ops::Range;
use std::sync::Arc;

/// Where a file under an edit changes, in the merge's words.
pub const ON_DISK: &str = " on disk";

pub fn version(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// The most of a file shown as text: a long log reads whole.
pub const MAX_TEXT: usize = 16 << 20;
/// Text above this is read but not edited, rendered or laid out here.
pub const MAX_EDIT: usize = 1 << 20;
/// Of text too long to show whole, the most shown: its first lines, or a
/// log's last, whole lines only.
pub const PART: usize = 2 << 20;

/// The lines of a file too long to show whole that show, read only: what
/// the operator can look at in place before opening it elsewhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub lines: usize,
    pub bytes: u64,
    pub whole: u64,
    /// The file's last lines (a log's), not its first.
    pub last: bool,
}

impl Part {
    /// How much of the file shows, in words.
    pub fn says(&self) -> String {
        format!(
            "{} {} lines: {} of {}",
            if self.last { "Its last" } else { "Its first" },
            self.lines,
            format::size(self.bytes),
            format::size(self.whole),
        )
    }
}

/// A Markdown text's blocks, and the lines (0-based) each came from.
#[derive(Clone)]
pub struct Rendering {
    pub blocks: Vec<Block>,
    pub lines: Vec<Range<usize>>,
}

impl Rendering {
    fn of(text: &str) -> Self {
        let (blocks, lines) = markdown::parse_lines(text).into_iter().unzip();
        Self { blocks, lines }
    }
}

#[derive(Clone)]
pub enum Show {
    Reading,
    /// Text in the code view; Markdown also has its rendering. With a
    /// part, only those lines of a file too long to show whole.
    Text {
        markdown: Option<Rendering>,
        part: Option<Part>,
    },
    /// A picture, decoded, and its size in pixels.
    Picture {
        image: Arc<RenderImage>,
        natural: zoom::Px,
    },
    /// Sound, video, a PDF or a 3D model: played or shown by the system's
    /// web view where the window holds one (ADR 0006), else by this
    /// computer's own program; never read here.
    Media(kinds::Kind),
    /// Why it is not shown inline, in a sentence: binary, too large, or
    /// read but not decoded here. Its own program and Download stand by it.
    Not(String),
    /// Deleted since the last commit: only its diff is left to show.
    Gone,
    Failed(String),
}

/// The file on disk against what an unsaved edit began from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OnDisk {
    #[default]
    Same,
    Changed,
    Deleted,
}

/// What the user is asked about a file's unsaved edit. One at a time: a
/// later question takes the place of the one before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Question {
    /// Editing was ended: discard the edit?
    Discard,
    /// The file changed or went under the edit: how to save it?
    Conflict,
    /// Its tab was asked to close: save the edit first?
    Close,
}

/// What follows once a save on its way lands, in the window that asked. With
/// more typed since, editing goes on, and a tab to close is saved again
/// first. A save that fails takes it along.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    Nothing,
    /// The edit was discarded meanwhile: if this save fails, it is over.
    Discarded,
    StopEditing(gpui::AnyWindowHandle),
    CloseTab(gpui::AnyWindowHandle),
}

#[derive(Clone)]
pub struct Opened {
    pub node: String,
    pub path: String,
    pub name: String,
    pub size: Option<u64>,
    pub show: Show,
    /// The text as last saved or read, as the file has it.
    pub saved: String,
    /// The version of `saved` on the device ([`api::version`]), which a
    /// save names so the node refuses it over a later change.
    pub base: String,
    /// JSON laid out for reading, shown while not editing; editing and
    /// saving use the file's own text.
    pub pretty: Option<String>,
    pub editing: bool,
    /// A save is on its way, and what follows it.
    pub saving: Option<After>,
    /// What is asked about its unsaved edit.
    pub asks: Option<Question>,
    /// Its text instead of its rendering: Markdown or JSON opened at a
    /// line.
    pub source: bool,
    /// What its repository says changed in it, when anything did.
    pub diff: Option<ahjo_files_contract::Diff>,
    /// The same, line by line: what the reader marks.
    pub changes: Option<crate::store::marks::Changes>,
    /// The diff read into lines and paired side by side, for its view.
    pub sides: Option<std::rc::Rc<Sides>>,
    pub diff_open: bool,
    /// The folds of unchanged lines opened in the changes view, by the
    /// first line each hides.
    pub diff_folds: std::collections::HashSet<usize>,
    /// The change the changes view was last taken to, from 0.
    pub diff_at: usize,
    /// What became of the file on disk under an unsaved edit.
    pub on_disk: OnDisk,
    /// The file as it was last read on disk, while that is not what the
    /// unsaved edit began from.
    pub theirs: Option<Theirs>,
    /// Their changes and the edit put together, while the view shows them
    /// in place of the editor.
    pub seeing: Option<std::rc::Rc<Seeing>>,
    /// The text a save was refused with, while the file is read to say what
    /// became of it: the question waits for that, and the view opens then
    /// unless something was typed since.
    pub see_due: Option<String>,
    /// The newest read or landed save the page heard about it, by the
    /// page's count.
    pub heard: u64,
    /// Each Save both since it was opened, for undo and redo to follow.
    pub joins: Vec<Joined>,
    /// How many of them the text holds.
    joined: usize,
    /// This open of a web page was dealt with outside the app (ADR 0006):
    /// run in the system's browser, or the user told why it could not.
    pub outside_done: bool,
    /// Why the web view cannot play or show this sound, video or model,
    /// once its page said so.
    pub cannot_show: Option<String>,
    /// This open's own number, which its player or model page names in what
    /// it says, so what the page of an earlier open of the same file says
    /// is too late.
    pub open_id: u64,
}

/// A diff's lines, and the same paired side by side; and for colouring
/// them as code, the file's language and what each line of the old file
/// and of the new starts inside (by line number, from 1).
pub struct Sides {
    pub rows: Vec<crate::store::diff::Row>,
    pub pairs: Vec<crate::store::diff::Pair>,
    pub lang: Option<&'static syntax::Lang>,
    old_carry: Vec<syntax::Carry>,
    new_carry: Vec<syntax::Carry>,
}

impl Sides {
    /// The diff of the file called `name`.
    pub fn of(name: &str, diff: &str) -> Self {
        use crate::store::diff::Kind;
        let rows = crate::store::diff::rows(diff);
        let pairs = crate::store::diff::pairs(&rows);
        let lang = syntax::lang(name).filter(|_| diff.len() <= syntax::MAX_BYTES);
        let (mut old_carry, mut new_carry) = (vec![], vec![]);
        if let Some(lang) = lang {
            let (mut old, mut new) = (syntax::Carry::default(), syntax::Carry::default());
            let keep =
                |carries: &mut Vec<syntax::Carry>, n: usize, at: &mut syntax::Carry, text: &str| {
                    if carries.len() <= n {
                        carries.resize(n + 1, syntax::Carry::default());
                    }
                    carries[n] = *at;
                    *at = syntax::spans(lang, text, *at).1;
                };
            for row in &rows {
                if row.kind == Kind::Hunk {
                    // Lines are missing before a hunk: start afresh.
                    (old, new) = Default::default();
                    continue;
                }
                if let Some(n) = row.old {
                    keep(&mut old_carry, n, &mut old, &row.text);
                }
                if let Some(n) = row.new {
                    keep(&mut new_carry, n, &mut new, &row.text);
                }
            }
        }
        Sides {
            rows,
            pairs,
            lang,
            old_carry,
            new_carry,
        }
    }

    /// The language, and what line `n` of the old file (or the new) starts
    /// inside: what colours it.
    pub fn paint(&self, n: usize, new: bool) -> Option<(&'static syntax::Lang, syntax::Carry)> {
        let carries = if new {
            &self.new_carry
        } else {
            &self.old_carry
        };
        Some((self.lang?, carries.get(n).copied().unwrap_or_default()))
    }
}

impl Opened {
    pub fn reading(node: String, path: String) -> Self {
        Self {
            name: super::store::paths::base_name(&path).to_owned(),
            node,
            path,
            size: None,
            show: Show::Reading,
            saved: String::new(),
            base: String::new(),
            pretty: None,
            editing: false,
            saving: None,
            asks: None,
            source: false,
            diff: None,
            changes: None,
            sides: None,
            diff_open: false,
            diff_folds: Default::default(),
            diff_at: 0,
            on_disk: OnDisk::Same,
            theirs: None,
            seeing: None,
            see_due: None,
            heard: 0,
            joins: vec![],
            joined: 0,
            outside_done: false,
            cannot_show: None,
            open_id: {
                static OPENS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                OPENS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            },
        }
    }

    pub fn key(&self) -> (String, String) {
        (self.node.clone(), self.path.clone())
    }

    /// It is at `path` from now on.
    pub fn go_to(&mut self, path: String) {
        self.name = super::store::paths::base_name(&path).to_owned();
        self.path = path;
    }

    /// After `sent` was written to `target` (this file, or a copy beside
    /// it), an edit that began from version `over`: the file as the device
    /// now has it.
    pub fn wrote(&mut self, target: &str, sent: &str, over: &str) {
        self.saving = None;
        self.same_on_disk();
        if target != self.path {
            self.go_to(target.to_owned());
        }
        let base = version(sent.as_bytes());
        if let Some(j) = self.joins.iter_mut().rfind(|j| j.after.1 == over) {
            j.after = (sent.to_owned(), base.clone());
        }
        self.begins_from(sent, base);
    }

    /// What was just written is not what `edit` begins from: a Save both
    /// was undone, or redone, while it was on its way.
    pub fn unjoined(&mut self, edit: &Draft) {
        self.begins_from(&edit.from, edit.base.clone());
        self.on_disk = OnDisk::Changed;
    }

    /// The edit begins from `text`, which is version `base` on the device:
    /// what Discard goes back to and the next save is held against, with
    /// its rendering.
    pub fn begins_from(&mut self, text: &str, base: String) {
        self.saved = text.to_owned();
        if matches!(
            self.show,
            Show::Text {
                markdown: Some(_),
                ..
            }
        ) {
            self.show = Show::Text {
                markdown: Some(Rendering::of(text)),
                part: None,
            };
        }
        self.pretty = pretty(&self.name, text);
        self.base = base;
    }

    /// The file is what the edit began from: nothing of theirs to see.
    pub fn same_on_disk(&mut self) {
        self.on_disk = OnDisk::Same;
        self.theirs = None;
        self.seeing = None;
        self.see_due = None;
    }

    /// Their changes shown in place of the editor: only while it is asked
    /// how to save over them.
    pub fn sees(&self) -> Option<&std::rc::Rc<Seeing>> {
        self.seeing
            .as_ref()
            .filter(|_| self.asks == Some(Question::Conflict))
    }

    /// Theirs is about to be put into the edit: `mine` becomes `both`,
    /// which begins from `theirs`.
    pub fn join(&mut self, mine: String, both: String, theirs: &str, version: String) {
        self.joins.truncate(self.joined);
        self.joins.push(Joined {
            mine,
            both,
            before: (self.saved.clone(), self.base.clone()),
            after: (theirs.to_owned(), version.clone()),
        });
        self.joined += 1;
        self.begins_from(theirs, version);
    }

    /// Follows undo and redo over each Save both: with theirs taken out
    /// again the edit begins from what it began from before, so saving it
    /// asks, and does not take their lines out unasked. Whether what it
    /// begins from changed.
    pub fn follow(&mut self, text: &str) -> bool {
        let (from, base);
        if self.joined > 0 && self.joins[self.joined - 1].mine == text {
            self.joined -= 1;
            (from, base) = self.joins[self.joined].before.clone();
            self.on_disk = OnDisk::Changed;
        } else if self.joins.get(self.joined).is_some_and(|j| j.both == text) {
            (from, base) = self.joins[self.joined].after.clone();
            self.joined += 1;
            self.on_disk = OnDisk::Same;
        } else {
            return false;
        }
        self.begins_from(&from, base);
        true
    }

    /// Its text is read and shown whole.
    pub fn whole(&self) -> bool {
        matches!(self.show, Show::Text { part: None, .. })
    }

    /// Text small enough to edit here, and whole: a part saved would
    /// replace the file with it.
    pub fn editable(&self) -> bool {
        self.whole() && self.saved.len() <= MAX_EDIT
    }
}

/// An edit not yet saved, and the version of the file it began from: a
/// save names that version, so a change made on the device meanwhile is
/// never overwritten unseen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub text: String,
    pub base: String,
    /// The text of `base`.
    pub from: String,
}

/// The file on disk under an unsaved edit: its version, and its text where
/// that can be shown beside the edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theirs {
    pub text: Option<String>,
    pub version: String,
}

/// An edit theirs was put into: its text before and after, and what it
/// began from before and after, with that text's version.
#[derive(Clone, Debug)]
pub struct Joined {
    mine: String,
    both: String,
    before: (String, String),
    after: (String, String),
}

/// An edit and a change on disk put together, as the view shows them.
pub struct Seeing {
    pub merge: Merge,
    /// The version of the file on disk it was made from: what Save both
    /// may write over.
    pub version: String,
    pub rows: Vec<merge::Row>,
    /// The rows a change to look at starts on.
    pub stops: Vec<usize>,
    /// What changed, in words.
    pub says: String,
    pub lang: Option<&'static syntax::Lang>,
    /// What each row starts inside, to colour it as code.
    pub carries: Vec<syntax::Carry>,
}

impl Seeing {
    /// The file called `name`.
    pub fn of(name: &str, merge: Merge, version: String) -> Self {
        let rows = merge.rows();
        let stops = merge.stops(&rows);
        let size: usize = rows.iter().map(|r| r.text.len()).sum();
        let lang = syntax::lang(name).filter(|_| size <= syntax::MAX_BYTES);
        let (mut now, mut gone) = (syntax::Carry::default(), syntax::Carry::default());
        let mut carries = vec![];
        for row in rows.iter().filter(|_| lang.is_some()) {
            let out = matches!(row.sign, merge::Sign::Gone | merge::Sign::Left);
            if !out && row.sign == merge::Sign::Plain {
                gone = now;
            }
            let at = if out { &mut gone } else { &mut now };
            carries.push(*at);
            if let Some(lang) = lang {
                *at = syntax::spans(lang, &row.text, *at).1;
            }
        }
        Seeing {
            says: merge.says(ON_DISK),
            merge,
            version,
            rows,
            stops,
            lang,
            carries,
        }
    }
}

/// After `sent` was saved: the edit still to keep, if the text is now
/// something else (typed while the save was on its way).
pub fn acknowledged(now: &str, sent: &str) -> Option<Draft> {
    (now != sent).then(|| Draft {
        text: now.to_string(),
        base: version(sent.as_bytes()),
        from: sent.to_string(),
    })
}

/// How a save is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Write {
    /// Over the version the edit began from, and only that.
    Save,
    /// Over whatever the device has now: the user chose it.
    Overwrite,
    /// Beside it, as a new file under a free name.
    Copy,
    /// Where it was deleted, as a new file: never over one made there since.
    Restore,
}

/// The name of the `n`th copy of `name` that keeps an edit.
pub fn copy_name(name: &str, n: usize) -> String {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    match n {
        1 => format!("{stem} (mine){ext}"),
        n => format!("{stem} (mine {n}){ext}"),
    }
}

pub fn picture_format(name: &str) -> Option<ImageFormat> {
    Some(match kinds::extension(name).as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "webp" => ImageFormat::Webp,
        "gif" => ImageFormat::Gif,
        "svg" => ImageFormat::Svg,
        "bmp" => ImageFormat::Bmp,
        "tif" | "tiff" => ImageFormat::Tiff,
        "ico" => ImageFormat::Ico,
        _ => return None,
    })
}

/// What a read file other than a picture shows as, its text, and JSON laid
/// out for reading.
pub fn show(name: &str, bytes: &[u8]) -> (Show, String, Option<String>) {
    let size = format::size(bytes.len() as u64);
    let kind = kinds::kind(name);
    if bytes.len() > MAX_TEXT {
        let last = kinds::extension(name) == "log";
        return match part(bytes, last) {
            Some((text, lines)) => {
                let part = Part {
                    lines,
                    bytes: text.len() as u64,
                    whole: bytes.len() as u64,
                    last,
                };
                (
                    Show::Text {
                        markdown: None,
                        part: Some(part),
                    },
                    text,
                    None,
                )
            }
            None => (
                Show::Not(format!("{size}, too large to show here")),
                String::new(),
                None,
            ),
        };
    }
    match kinds::as_text(bytes) {
        Some(text) => {
            let small = text.len() <= MAX_EDIT;
            let markdown = (small && kind == kinds::Kind::Markdown).then(|| Rendering::of(&text));
            let pretty = if small { pretty(name, &text) } else { None };
            (
                Show::Text {
                    markdown,
                    part: None,
                },
                text,
                pretty,
            )
        }
        None => (
            Show::Not(format!("{size} of binary, not shown here")),
            String::new(),
            None,
        ),
    }
}

/// The whole lines in the first [`PART`] bytes of `bytes`, or the last
/// when `last`, and how many: none when they are not text.
fn part(bytes: &[u8], last: bool) -> Option<(String, usize)> {
    let cut = if last {
        let from = bytes.len().saturating_sub(PART);
        let rest = &bytes[from..];
        // Begin after the line the cut fell in, unless it fell on a start.
        let start = if from == 0 || bytes[from - 1] == b'\n' {
            0
        } else {
            rest.iter().position(|&b| b == b'\n')? + 1
        };
        &rest[start..]
    } else {
        let head = &bytes[..PART.min(bytes.len())];
        &head[..head.iter().rposition(|&b| b == b'\n')? + 1]
    };
    let text = kinds::as_text(cut)?;
    let lines = text.lines().count();
    Some((text, lines))
}

/// JSON laid out for reading, when that differs from its text: a JSON
/// file, or any file whose text is JSON on one line.
pub fn pretty(name: &str, text: &str) -> Option<String> {
    let body = text.trim();
    let one_line = !body.contains('\n') && (body.starts_with('{') || body.starts_with('['));
    if kinds::kind(name) != kinds::Kind::Json && !one_line {
        return None;
    }
    serde_json::from_str::<serde::de::IgnoredAny>(text).ok()?;
    Some(lay_out(body)).filter(|p| p != text)
}

/// Valid JSON laid out two spaces to a level, its keys in their order.
fn lay_out(json: &str) -> String {
    let mut out = String::with_capacity(json.len() * 2);
    let mut depth = 0usize;
    let (mut quoted, mut escaped) = (false, false);
    let mut chars = json.chars().peekable();
    let newline = |out: &mut String, depth: usize| {
        out.push('\n');
        out.push_str(&"  ".repeat(depth));
    };
    while let Some(c) = chars.next() {
        if quoted {
            out.push(c);
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => quoted = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => {
                quoted = true;
                out.push(c);
            }
            '{' | '[' => {
                out.push(c);
                while chars.peek().is_some_and(|c| c.is_whitespace()) {
                    chars.next();
                }
                if matches!(chars.peek(), Some('}' | ']')) {
                    out.push(chars.next().unwrap_or_default());
                } else {
                    depth += 1;
                    newline(&mut out, depth);
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                newline(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(c);
                newline(&mut out, depth);
            }
            ':' => out.push_str(": "),
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_too_long_to_show_whole_shows_whole_lines_of_its_start_or_a_logs_end() {
        let lines: String = (1..=2_000_000).map(|n| format!("{n:08}\n")).collect();
        assert!(lines.len() > MAX_TEXT);
        let (s, text, _) = show("big.txt", lines.as_bytes());
        let Show::Text {
            markdown: None,
            part: Some(part),
        } = s
        else {
            panic!("its first lines");
        };
        assert!(
            text.starts_with("00000001\n00000002\n") && text.ends_with('\n') && text.len() <= PART
        );
        assert!(lines[text.len()..].starts_with(&format!("{:08}\n", part.lines + 1)));
        assert_eq!(part.lines, text.lines().count());
        assert_eq!(
            (part.bytes, part.whole),
            (text.len() as u64, lines.len() as u64)
        );
        assert!(!part.last);
        assert!(
            part.says()
                .starts_with(&format!("Its first {} lines: 2 MB of ", part.lines))
        );

        let (s, text, _) = show("big.log", lines.as_bytes());
        let Show::Text {
            part: Some(part), ..
        } = s
        else {
            panic!("its last lines");
        };
        assert!(text.ends_with("01999999\n02000000\n") && text.len() <= PART);
        let before = &lines[..lines.len() - text.len()];
        assert!(before.ends_with('\n'), "whole lines only: {:?}", &text[..8]);
        assert!(part.last && part.says().starts_with("Its last"));

        let opened = Opened {
            show: Show::Text {
                markdown: None,
                part: Some(part),
            },
            saved: "small".into(),
            ..Opened::reading("n".into(), "/big.log".into())
        };
        assert!(!opened.editable(), "a part saved would replace the file");

        let mut binary = lines.into_bytes();
        binary[10] = 0;
        assert!(matches!(
            show("big.txt", &binary).0,
            Show::Not(why) if why.ends_with("too large to show here")
        ));
    }

    #[test]
    fn files_show_by_kind() {
        assert!(matches!(
            show("a.md", b"# hi").0,
            Show::Text {
                markdown: Some(_),
                part: None
            }
        ));
        let (s, text, pretty) = show("a.json", br#"{"a":1}"#);
        assert!(matches!(
            s,
            Show::Text {
                markdown: None,
                part: None
            }
        ));
        assert_eq!(text, r#"{"a":1}"#, "edited and saved as the file has it");
        assert_eq!(pretty.as_deref(), Some("{\n  \"a\": 1\n}"), "read laid out");
        assert_eq!(show("b.json", b"{\n  \"a\": 1\n}").2, None);
        assert_eq!(
            show("slot-0", br#"{"pid": 1, "note": "x"}"#).2.as_deref(),
            Some("{\n  \"pid\": 1,\n  \"note\": \"x\"\n}"),
            "JSON on one line is laid out whatever the name, its keys in order"
        );
        assert_eq!(
            show("a.json", br#"{"b":[1,{}],"a":"x, \"y\": {z}"}"#)
                .2
                .as_deref(),
            Some("{\n  \"b\": [\n    1,\n    {}\n  ],\n  \"a\": \"x, \\\"y\\\": {z}\"\n}")
        );
        assert_eq!(show("notes.txt", b"[not json").2, None);
        assert!(
            matches!(show("a.bin", &[0, 1, 2]).0, Show::Not(t) if t == "3 B of binary, not shown here")
        );
        assert!(matches!(show("notes", b"plain words").0, Show::Text { .. }));
    }

    #[test]
    fn a_save_answered_keeps_what_was_typed_after_it() {
        // Saved B over A, then typed back to A before the answer: A is
        // still an edit, of the version B.
        let kept = acknowledged("A", "B").expect("A differs from what was saved");
        assert_eq!(kept.text, "A");
        assert_eq!(kept.base, version(b"B"));
        assert_eq!(acknowledged("B", "B"), None);
    }

    #[test]
    fn a_copy_of_an_edit_takes_a_name_beside_the_file() {
        assert_eq!(copy_name("plan.md", 1), "plan (mine).md");
        assert_eq!(copy_name("plan.md", 3), "plan (mine 3).md");
        assert_eq!(copy_name("Makefile", 1), "Makefile (mine)");
        assert_eq!(copy_name(".env", 2), ".env (mine 2)");
    }
}
