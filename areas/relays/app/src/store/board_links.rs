//! What a run's board links to under each step (desk AH56, AH57, the
//! prototype `r2-board-links` in `ahjo-k8fg`): the brief each seat was
//! sent, what the chosen attempt gave, and its gate's verdict. Each link
//! opens a file beside the board, or reads a text that has no file.

use super::attempts::{Deciding, Outcome, outcome};
use super::attempts_grid::{Kind as ItemKind, Looked, join, kind_of, label_of, path_of, shown};
use ahjo_relays_contract::{AttemptVerdict, RunEvidence, StepAttempt};

/// One line of links, at the board's scale of one.
pub const LINE: f32 = 17.;
/// A folder's small pictures, and the room between them.
pub const PICTURE_W: f32 = 48.;
pub const PICTURE_H: f32 = 27.;
pub const PICTURE_GAP: f32 = 4.;
/// Between a card and its links.
pub const ABOVE: f32 = 6.;
/// The pictures and the other files a folder shows; the rest are its
/// "more", which opens the folder.
const MOST_PICTURES: usize = 4;
const MOST_FILES: usize = 3;

/// What a link opens.
#[derive(Clone, Debug, PartialEq)]
pub enum Opens {
    /// A file or folder on the node, beside the board.
    Path(String),
    /// A text with no file of its own: its title and its words.
    Text(String, String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub words: String,
    pub opens: Opens,
}

/// One row under a step.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    /// Links in words, on one line.
    Words(Vec<Link>),
    /// A folder's pictures, small; each link names its file.
    Pictures(Vec<Link>),
}

impl Row {
    pub fn height(&self) -> f32 {
        match self {
            Row::Words(_) => LINE,
            Row::Pictures(_) => PICTURE_H + PICTURE_GAP,
        }
    }
}

/// The room a step's rows take under it.
pub fn height(rows: &[Row]) -> f32 {
    if rows.is_empty() {
        return 0.;
    }
    ABOVE + rows.iter().map(Row::height).sum::<f32>()
}

/// A step's rows: what went in, then what came out.
pub fn rows(briefs: Vec<Link>, outputs: Vec<Row>) -> Vec<Row> {
    let mut rows = Vec::new();
    if !briefs.is_empty() {
        rows.push(Row::Words(briefs));
    }
    rows.extend(outputs);
    rows
}

/// The attempt a step's links are for: the one chosen on its card, else
/// the latest.
pub fn chosen(attempts: &[StepAttempt], chosen: Option<i64>) -> Option<&StepAttempt> {
    chosen
        .and_then(|n| attempts.iter().find(|a| a.attempt == n))
        .or(attempts.last())
}

/// The briefs a step's seats were sent in one attempt, each seat's first;
/// a seat is named when the step has more than one.
pub fn briefs(
    evidence: Option<&RunEvidence>,
    step: &str,
    attempt: i64,
    seat_name: impl Fn(&str) -> String,
) -> Vec<Link> {
    let mut seen: Vec<&str> = Vec::new();
    let mut paths = Vec::new();
    for brief in evidence.into_iter().flat_map(|e| &e.briefs) {
        if brief.step_id == step && brief.attempt == attempt && !seen.contains(&&*brief.seat_id) {
            seen.push(&brief.seat_id);
            paths.push((brief.seat_id.as_str(), brief.path.clone()));
        }
    }
    let named = paths.len() > 1;
    paths
        .into_iter()
        .map(|(seat, path)| Link {
            words: if named {
                format!("brief · {}", seat_name(seat))
            } else {
                "brief".into()
            },
            opens: Opens::Path(path),
        })
        .collect()
}

/// What one attempt gave: each output by its label; a folder's first
/// pictures small, its first other files by name, and how many more it
/// holds; a text that is no path, read whole. `looked` answers what
/// reading a path found; until then a path is one link to itself.
pub fn outputs<'a>(
    attempt: &StepAttempt,
    cwd: &str,
    looked: impl Fn(&str) -> Option<&'a Looked>,
) -> Vec<Row> {
    let mut rows = Vec::new();
    let one = |words: String, opens: Opens| Row::Words(vec![Link { words, opens }]);
    for o in &attempt.outputs {
        let label = label_of(o);
        let Some(path) = path_of(o) else {
            rows.push(one(
                format!("{label} · {}", first_line(&o.text.text)),
                Opens::Text(
                    format!("{label} · attempt {}", attempt.attempt),
                    o.text.text.clone(),
                ),
            ));
            continue;
        };
        let Some(Looked::Folder(files)) = looked(&path) else {
            rows.push(one(
                format!("{label} · {}", shortened(&path, cwd)),
                Opens::Path(path),
            ));
            continue;
        };
        rows.push(one(
            format!("{label} · {}/", shortened(&path, cwd)),
            Opens::Path(path.clone()),
        ));
        let file = |name: &String| Link {
            words: name.clone(),
            opens: Opens::Path(join(&path, name)),
        };
        let (pictures, others): (Vec<_>, Vec<_>) = shown(files)
            .map(|(name, _)| name)
            .partition(|name| kind_of(name) == ItemKind::Picture);
        if !pictures.is_empty() {
            rows.push(Row::Pictures(
                pictures
                    .iter()
                    .take(MOST_PICTURES)
                    .map(|n| file(n))
                    .collect(),
            ));
        }
        for name in others.iter().take(MOST_FILES) {
            rows.push(Row::Words(vec![file(name)]));
        }
        let more =
            pictures.len().saturating_sub(MOST_PICTURES) + others.len().saturating_sub(MOST_FILES);
        if more > 0 {
            rows.push(one(format!("{more} more"), Opens::Path(path.clone())));
        }
    }
    rows
}

/// A gate's verdict on an attempt, read whole: its reason and evidence,
/// after `word`, what the attempt came to at that gate.
pub fn verdict(v: &AttemptVerdict, attempt: i64, word: &str) -> Link {
    let mut text = v.reason.text.trim().to_owned();
    for e in &v.evidence {
        text += &format!("\n• {}", e.text.text);
    }
    let title = if v.gate_title.is_empty() {
        &v.gate_id
    } else {
        &v.gate_title
    };
    // One still deciding has no reason yet.
    let words = match first_line(&v.reason.text) {
        why if why.is_empty() => word.to_owned(),
        why => format!("{word} · {why}"),
    };
    Link {
        words,
        opens: Opens::Text(format!("{title} · attempt {attempt}"), text),
    }
}

/// What the attempt came to at one gate, in the words and colours the
/// attempts use.
pub fn gate_outcome(attempt: &StepAttempt, gate: &str, deciding: &Deciding) -> Outcome {
    let mut at_gate = attempt.clone();
    at_gate
        .verdicts
        .retain(|v| v.gate_id == gate && !v.superseded);
    outcome(&at_gate, deciding)
}

/// The gate's latest verdict on the attempt, if it judged it.
pub fn verdict_of<'a>(attempt: &'a StepAttempt, gate: &str) -> Option<&'a AttemptVerdict> {
    attempt
        .verdicts
        .iter()
        .rfind(|v| v.gate_id == gate && !v.superseded)
}

/// Its first line that says something, without a leading verdict word the
/// link already says ("FAIL. The canopy…" reads "The canopy…").
fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let lower = line.to_ascii_lowercase();
    for word in ["pass", "fail"] {
        if lower.starts_with(word) && line[word.len()..].starts_with(['.', ':', ' ']) {
            return line[word.len()..]
                .trim_start_matches(['.', ':', ' '])
                .to_owned();
        }
    }
    line.to_owned()
}

/// A path as the run's folder sees it, else its last name.
fn shortened(path: &str, cwd: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let base = cwd.trim_end_matches(['/', '\\']);
    if !base.is_empty()
        && let Some(rest) = trimmed.strip_prefix(base)
        && let Some(rest) = rest.strip_prefix(['/', '\\'])
        && !rest.is_empty()
    {
        return rest.to_owned();
    }
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(trimmed)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_relays_contract::{AttemptOutput, EvidenceText, RunBrief};

    fn attempt(n: i64, outputs: Vec<AttemptOutput>) -> StepAttempt {
        serde_json::from_value(serde_json::json!({
            "attempt": n, "status": "done", "started_seq": 1, "started_at": "",
            "outputs": [], "verdicts": []
        }))
        .map(|mut a: StepAttempt| {
            a.outputs = outputs;
            a
        })
        .unwrap()
    }
    fn output(label: &str, text: &str, path: &str) -> AttemptOutput {
        AttemptOutput {
            port_id: "port_out".into(),
            label: label.into(),
            kind: "text".into(),
            text: EvidenceText::of(text),
            path: path.into(),
        }
    }
    fn brief(step: &str, seat: &str, attempt: i64, seq: u64) -> RunBrief {
        RunBrief {
            step_id: step.into(),
            seat_id: seat.into(),
            attempt,
            dispatch_seq: seq,
            path: format!("/seats/{seq}/brief.md"),
        }
    }

    #[test]
    fn a_step_links_the_brief_each_seat_was_first_sent_in_the_chosen_attempt() {
        let evidence = RunEvidence {
            run_id: "r".into(),
            problems: vec![],
            briefs: vec![
                brief("build", "builder", 1, 7),
                // Sent again in the same attempt: the first is its brief.
                brief("build", "builder", 1, 16),
                brief("build", "builder", 2, 30),
                brief("critic", "critic", 1, 20),
            ],
            files: vec![],
            written: vec![],
            truncated: false,
        };
        let one = briefs(Some(&evidence), "build", 1, |s| s.to_owned());
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].words, "brief");
        assert_eq!(one[0].opens, Opens::Path("/seats/7/brief.md".into()));
        let two = briefs(Some(&evidence), "build", 2, |s| s.to_owned());
        assert_eq!(two[0].opens, Opens::Path("/seats/30/brief.md".into()));
        let mut pair = evidence.clone();
        pair.briefs.push(brief("build", "reviewer", 2, 31));
        let named: Vec<_> = briefs(Some(&pair), "build", 2, |s| s.to_uppercase())
            .into_iter()
            .map(|l| l.words)
            .collect();
        assert_eq!(named, ["brief · BUILDER", "brief · REVIEWER"]);
    }

    fn words(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::Words(links) => links
                    .iter()
                    .map(|l| l.words.clone())
                    .collect::<Vec<_>>()
                    .join(" | "),
                Row::Pictures(links) => format!(
                    "[{}]",
                    links
                        .iter()
                        .map(|l| l.words.clone())
                        .collect::<Vec<_>>()
                        .join(" ")
                ),
            })
            .collect()
    }

    #[test]
    fn a_folder_output_links_itself_its_first_pictures_and_files_and_the_rest() {
        let folder = "/work/media/attempt-4";
        let a = attempt(4, vec![output("Shots folder", folder, "")]);
        let unread = outputs(&a, "/work", |_| None);
        assert_eq!(words(&unread), ["Shots folder · media/attempt-4"]);
        let mut files: Vec<(String, u64)> = (1..=6).map(|n| (format!("pose-{n}.png"), 1)).collect();
        files.extend(
            [".hidden", "NOTES.txt", "fly.mp4", "frames.csv", "perf.json"]
                .map(|n| (n.to_owned(), 1)),
        );
        let listed = Looked::Folder(files);
        let out = outputs(&a, "/elsewhere", |p| (p == folder).then_some(&listed));
        assert_eq!(
            words(&out),
            [
                "Shots folder · attempt-4/",
                "[pose-1.png pose-2.png pose-3.png pose-4.png]",
                "NOTES.txt",
                "fly.mp4",
                "frames.csv",
                // Two pictures and one file are not shown.
                "3 more",
            ]
        );
        let Row::Pictures(pictures) = &out[1] else {
            panic!("pictures")
        };
        assert_eq!(
            pictures[0].opens,
            Opens::Path(format!("{folder}/pose-1.png"))
        );
        let Row::Words(more) = &out[5] else {
            panic!("more")
        };
        assert_eq!(more[0].opens, Opens::Path(folder.into()));
        let all = rows(vec![], out.clone());
        assert_eq!(height(&all), ABOVE + 5. * LINE + PICTURE_H + PICTURE_GAP);
    }

    #[test]
    fn a_text_output_reads_whole_and_a_file_output_opens_its_file() {
        let a = attempt(
            2,
            vec![
                output("Verdict", "FAIL. The canopy breaks.\n\n1. MAJOR", ""),
                output("Result", "", "/work/out/result.png"),
            ],
        );
        let rows = outputs(&a, "/work", |_| Some(&Looked::File));
        assert_eq!(
            words(&rows),
            ["Verdict · The canopy breaks.", "Result · out/result.png"]
        );
        let (Row::Words(text), Row::Words(file)) = (&rows[0], &rows[1]) else {
            panic!("words")
        };
        assert_eq!(
            text[0].opens,
            Opens::Text(
                "Verdict · attempt 2".into(),
                "FAIL. The canopy breaks.\n\n1. MAJOR".into()
            )
        );
        assert_eq!(file[0].opens, Opens::Path("/work/out/result.png".into()));
    }

    #[test]
    fn the_links_follow_the_attempt_chosen_else_the_latest() {
        let all = [attempt(1, vec![]), attempt(2, vec![]), attempt(3, vec![])];
        assert_eq!(chosen(&all, Some(2)).map(|a| a.attempt), Some(2));
        assert_eq!(chosen(&all, None).map(|a| a.attempt), Some(3));
        assert_eq!(chosen(&all, Some(9)).map(|a| a.attempt), Some(3));
        assert!(chosen(&[], Some(1)).is_none());
    }

    #[test]
    fn a_gate_says_what_the_attempt_came_to_there_as_its_number_does() {
        let verdict = |gate: &str, word: &str, pending: bool| {
            serde_json::from_value::<AttemptVerdict>(serde_json::json!({
                "gate_id": gate, "evaluation_seq": 1, "verdict": word,
                "pending": pending, "reason": {"text": "", "bytes": 0}, "evidence": []
            }))
            .unwrap()
        };
        let mut a = attempt(1, vec![]);
        a.verdicts = vec![verdict("review", "", true), verdict("other", "fail", false)];
        let none = Deciding::default();
        let stopped = Deciding {
            is_stopped: true,
            ..none.clone()
        };
        let waiting = Deciding {
            waiting: std::collections::HashSet::from(["review".to_owned()]),
            ..stopped.clone()
        };
        // Its judge works on it, unless the gate waits for the user.
        assert_eq!(gate_outcome(&a, "review", &none), Outcome::Judging);
        assert_eq!(gate_outcome(&a, "review", &waiting), Outcome::Waiting);
        // Nobody judges in a run that is blocked or stopped.
        assert_eq!(gate_outcome(&a, "review", &stopped), Outcome::Stopped);
        // Deciding still, it has no reason to give after its word.
        assert_eq!(
            super::verdict(&a.verdicts[0], 1, "judging").words,
            "judging"
        );
        // Another gate's verdict is not this one's.
        a.verdicts[0] = verdict("review", "pass", false);
        assert_eq!(gate_outcome(&a, "review", &none), Outcome::Pass);
    }
}
