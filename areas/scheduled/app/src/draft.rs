//! The editor's one draft, from opening to saved or let go. Opening,
//! changing, leaving, submitting and the node's answers all go through
//! [`Editor`], and each answer names the draft it was for, so a late
//! answer or a late dismissal never reaches a newer draft. What the
//! fields show and where the keyboard is are the page's; what a form
//! means as a command is [`crate::form`]'s.

use crate::form::{PromptForm, Save};

/// How long a second ask to discard is taken as meaning it.
pub const CONFIRM_MS: u64 = 3_000;

/// What the editor says when a changed draft is asked to go.
pub const ASK_DISCARD: &str =
    "This prompt has unsaved changes. Do the same once more to discard them.";

/// What the editor says when asked to go while its save is unanswered.
pub const SAVING: &str = "Saving: wait for the node's answer.";

/// Which draft: one per opening.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DraftId(u64);

/// What the editor says under its fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    /// Why it was not saved.
    Error(String),
    /// A word about the draft.
    Note(String),
}

/// The draft open in the editor.
#[derive(Clone, Debug)]
pub struct Draft {
    pub id: DraftId,
    pub form: PromptForm,
    /// Changed since it opened or last saved.
    pub dirty: bool,
    /// When leaving was asked for once, Unix ms.
    discard_armed: Option<u64>,
    /// Its save is sent and not answered.
    pub busy: bool,
    pub said: Option<Said>,
}

/// The editor: at most one draft at a time.
#[derive(Default)]
pub struct Editor {
    next: u64,
    pub draft: Option<Draft>,
    /// Asking to discard a draft waits for as long as it is said, for a
    /// place where doing the same again takes a menu and not one key.
    is_patient: bool,
}

impl Editor {
    pub fn new(is_patient: bool) -> Editor {
        Editor {
            is_patient,
            ..Editor::default()
        }
    }

    pub fn is_open(&self) -> bool {
        self.draft.is_some()
    }

    pub fn busy(&self) -> bool {
        self.draft.as_ref().is_some_and(|d| d.busy)
    }

    pub fn form(&self) -> Option<&PromptForm> {
        self.draft.as_ref().map(|d| &d.form)
    }

    /// Whether the open draft may be let go now (Escape, a press outside,
    /// another opening). Never while its save is unanswered; a changed
    /// draft asks first, and the same ask again within
    /// [`CONFIRM_MS`] (while the question is said, for a patient editor)
    /// lets it go.
    pub fn may_leave(&mut self, now: u64) -> bool {
        let Some(d) = &mut self.draft else {
            return true;
        };
        if d.busy {
            d.said = Some(Said::Note(SAVING.into()));
            return false;
        }
        if !d.dirty {
            return true;
        }
        let is_asked = matches!(&d.said, Some(Said::Note(said)) if said == ASK_DISCARD);
        if d.discard_armed
            .is_some_and(|at| now.saturating_sub(at) < CONFIRM_MS || (self.is_patient && is_asked))
        {
            d.discard_armed = None;
            return true;
        }
        d.discard_armed = Some(now);
        d.said = Some(Said::Note(ASK_DISCARD.into()));
        false
    }

    /// Opens `form` as the draft if the open one may be left, asked once.
    /// Gives the new draft's id and the one it replaced, whose popup the
    /// page closes.
    pub fn open(&mut self, form: PromptForm, now: u64) -> Option<(DraftId, Option<DraftId>)> {
        if !self.may_leave(now) {
            return None;
        }
        self.next += 1;
        let id = DraftId(self.next);
        let old = self.draft.replace(Draft {
            id,
            form,
            dirty: false,
            discard_armed: None,
            busy: false,
            said: None,
        });
        Some((id, old.map(|d| d.id)))
    }

    /// The user changed the draft.
    pub fn change(&mut self, f: impl FnOnce(&mut PromptForm)) {
        if let Some(d) = &mut self.draft {
            f(&mut d.form);
            d.dirty = true;
            d.discard_armed = None;
            d.said = None;
        }
    }

    /// The app sets something in the draft itself, which is no change of
    /// the user's; not while its save is on its way.
    pub fn adjust(&mut self, f: impl FnOnce(&mut PromptForm)) {
        if let Some(d) = self.draft.as_mut().filter(|d| !d.busy) {
            f(&mut d.form);
        }
    }

    /// The draft holds something of the user's: words or a choice, a
    /// prompt being edited or copied, or a save on its way.
    pub fn is_held(&self) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|d| d.dirty || d.busy || d.form.id.is_some() || d.form.copy_of.is_some())
    }

    /// A word about the draft, under its fields.
    pub fn say(&mut self, note: String) {
        if let Some(d) = &mut self.draft {
            d.said = Some(Said::Note(note));
        }
    }

    /// The command that saves the draft, once it is valid and no save of
    /// it is unanswered; it is busy until [`Editor::answered`]. An
    /// invalid draft says why and gives nothing.
    pub fn submit(&mut self, now: jiff::Timestamp) -> Option<(DraftId, String, Save)> {
        let d = self.draft.as_mut().filter(|d| !d.busy)?;
        if let Some(why) = d.form.error(now) {
            d.said = Some(Said::Error(why.into()));
            return None;
        }
        d.busy = true;
        d.said = None;
        Some((d.id, d.form.node.clone(), d.form.save()))
    }

    /// The copy a draft duplicates exists now, as `prompt`: from here on
    /// the draft edits it, so a retry after a refused edit makes no
    /// second copy.
    pub fn copied(&mut self, id: DraftId, prompt: &str) {
        if let Some(d) = self.draft.as_mut().filter(|d| d.id == id) {
            d.form.id = Some(prompt.to_string());
            d.form.copy_of = None;
        }
    }

    /// The node's answer to draft `id`'s save. Saved, the draft is done:
    /// true when it was the open one, whose popup the page closes.
    /// Refused, it stays as typed and says why. An answer for a draft no
    /// longer open changes nothing.
    pub fn answered(&mut self, id: DraftId, answer: Result<(), String>) -> bool {
        let Some(d) = self.draft.as_mut().filter(|d| d.id == id) else {
            return false;
        };
        d.busy = false;
        match answer {
            Ok(()) => {
                self.draft = None;
                true
            }
            Err(e) => {
                d.said = Some(Said::Error(e));
                false
            }
        }
    }

    /// Draft `id`'s popup closed: it goes, unless a newer draft is open.
    /// True when it was the open one.
    pub fn closed(&mut self, id: DraftId) -> bool {
        if self.draft.as_ref().is_some_and(|d| d.id == id) {
            self.draft = None;
            return true;
        }
        false
    }

    /// What the open draft last said: why it was refused, or a note.
    pub fn said(&self) -> Option<&Said> {
        self.draft.as_ref()?.said.as_ref()
    }

    /// The prompt `id` is gone: a draft editing it goes too. The draft
    /// that went, if one did.
    pub fn deleted(&mut self, prompt: &str) -> Option<DraftId> {
        let d = self
            .draft
            .as_ref()
            .filter(|d| d.form.id.as_deref() == Some(prompt))?;
        let id = d.id;
        self.draft = None;
        Some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_scheduled_contract::{Schedule, ScheduledPrompt, Target};

    fn alpha() -> Target {
        Target {
            session_name: "alpha".into(),
            unix_user: String::new(),
        }
    }

    fn written(prompt: &str) -> PromptForm {
        let mut f = PromptForm::new("n", vec![alpha()]);
        f.prompt = prompt.into();
        f
    }

    fn stored(schedule: Schedule) -> ScheduledPrompt {
        serde_json::from_value(serde_json::json!({
            "id": "tsk_a", "name": "a", "prompt": "echo a",
            "targets": [{"session_name": "alpha"}],
            "schedule": schedule,
            "enabled": true, "paused": false,
            "created_at": "2026-06-27T14:00:00Z",
            "updated_at": "2026-06-27T14:00:00Z"
        }))
        .unwrap()
    }

    #[test]
    fn a_changed_draft_is_left_only_when_asked_twice() {
        let mut e = Editor::default();
        let (first, _) = e.open(written(""), 0).unwrap();
        e.change(|f| f.prompt = "x".into());
        assert!(e.open(written("other"), 1_000).is_none(), "asked once");
        assert_eq!(
            e.draft.as_ref().unwrap().said,
            Some(Said::Note(ASK_DISCARD.into()))
        );
        assert_eq!(e.form().unwrap().prompt, "x", "the draft is kept");
        let (second, replaced) = e.open(written("other"), 2_000).unwrap();
        assert_eq!(replaced, Some(first), "asked twice, the first goes");
        assert_ne!(first, second);
        e.change(|f| f.prompt = "y".into());
        assert!(!e.may_leave(10_000));
        assert!(!e.may_leave(14_000), "too late: it asks again");
        assert!(e.may_leave(15_000));
    }

    #[test]
    fn a_draft_saving_is_not_left_nor_saved_twice() {
        let mut e = Editor::default();
        e.open(written("echo a"), 0).unwrap();
        assert!(e.submit(jiff::Timestamp::now()).is_some());
        assert!(
            e.submit(jiff::Timestamp::now()).is_none(),
            "one save at a time"
        );
        assert!(!e.may_leave(0));
        assert!(e.open(written("b"), 0).is_none(), "nor replaced");
    }

    #[test]
    fn a_late_dismissal_or_answer_leaves_the_newer_draft() {
        let mut e = Editor::default();
        let (old, _) = e.open(written("echo old"), 0).unwrap();
        let (new, replaced) = e.open(written("echo new"), 0).unwrap();
        assert_eq!(replaced, Some(old));
        assert!(!e.closed(old), "the old popup's dismissal comes late");
        assert!(!e.answered(old, Ok(())), "and an old answer");
        assert!(!e.answered(old, Err("refused".into())));
        let d = e.draft.as_ref().unwrap();
        assert_eq!(
            (d.id, d.form.prompt.as_str(), &d.said),
            (new, "echo new", &None)
        );
        assert!(e.closed(new));
        assert!(!e.is_open());
    }

    #[test]
    fn a_patient_editor_asks_for_as_long_as_it_says_so() {
        let mut e = Editor::new(true);
        e.open(written(""), 0).unwrap();
        e.change(|f| f.prompt = "echo kept".into());
        assert!(!e.may_leave(0));
        assert!(e.may_leave(60_000), "still said");
        assert!(!e.may_leave(60_000));
        e.say("A word of something else.".into());
        assert!(!e.may_leave(120_000), "no longer said: asked anew");
    }

    #[test]
    fn a_refused_save_keeps_the_words_and_says_why() {
        let mut e = Editor::default();
        e.open(written(""), 0).unwrap();
        e.change(|f| f.prompt = "echo kept".into());
        let (id, _, _) = e.submit(jiff::Timestamp::now()).unwrap();
        assert!(!e.answered(id, Err("no such session".into())));
        let d = e.draft.as_ref().unwrap();
        assert_eq!(d.form.prompt, "echo kept");
        assert_eq!(d.said, Some(Said::Error("no such session".into())));
        assert!(!d.busy && d.dirty, "it can be saved again");
        let (again, _, _) = e.submit(jiff::Timestamp::now()).unwrap();
        assert!(e.answered(again, Ok(())));
        assert!(!e.is_open(), "saved, it is done");
    }

    #[test]
    fn an_invalid_draft_says_why_and_sends_nothing() {
        let mut e = Editor::default();
        e.open(PromptForm::new("n", vec![]), 0).unwrap();
        e.change(|f| f.prompt = "echo".into());
        assert!(e.submit(jiff::Timestamp::now()).is_none());
        let d = e.draft.as_ref().unwrap();
        assert_eq!(
            d.said,
            Some(Said::Error("Add at least one target session.".into()))
        );
        assert!(!d.busy);
    }

    #[test]
    fn a_retry_after_the_copy_was_made_edits_that_copy() {
        let mut e = Editor::default();
        let original = stored(Schedule {
            kind: "interval".into(),
            every_minutes: 60,
            timezone: "UTC".into(),
            ..Schedule::default()
        });
        e.open(PromptForm::duplicate("n", &original, None), 0)
            .unwrap();
        let (id, _, save) = e.submit(jiff::Timestamp::now()).unwrap();
        assert!(matches!(save, Save::Copy(..)), "{save:?}");
        e.copied(id, "tsk_copy");
        assert!(!e.answered(id, Err("refused".into())));
        let (_, _, retry) = e.submit(jiff::Timestamp::now()).unwrap();
        match retry {
            Save::Edit(edit) => assert_eq!(edit.id, "tsk_copy"),
            other => panic!("a second copy: {other:?}"),
        }
    }

    #[test]
    fn an_edit_with_its_cadence_untouched_leaves_the_schedule_to_the_node() {
        let mut e = Editor::default();
        // A cadence the form says as Cron, saved as it is.
        let p = stored(Schedule {
            kind: "cron".into(),
            expression: "*/7 9-17 * * 1-5".into(),
            timezone: "Europe/Helsinki".into(),
            ..Schedule::default()
        });
        e.open(PromptForm::edit("n", &p, None), 0).unwrap();
        e.change(|f| f.prompt = "echo changed".into());
        match e.submit(jiff::Timestamp::now()).unwrap().2 {
            Save::Edit(edit) => {
                assert_eq!(edit.prompt.as_deref(), Some("echo changed"));
                assert_eq!(
                    (edit.every, edit.cron, edit.at, edit.timezone),
                    (None, None, None, None),
                    "the schedule is not sent"
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_deleted_prompts_draft_goes_with_it() {
        let mut e = Editor::default();
        let p = stored(Schedule {
            kind: "interval".into(),
            every_minutes: 60,
            ..Schedule::default()
        });
        let (id, _) = e.open(PromptForm::edit("n", &p, None), 0).unwrap();
        assert_eq!(e.deleted("tsk_other"), None);
        assert_eq!(e.deleted("tsk_a"), Some(id));
        assert!(!e.is_open());
    }
}
