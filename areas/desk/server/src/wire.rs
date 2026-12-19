//! Between the contract's types and the records'.

use ahjo_core::TypedCommand;
use ahjo_desk_contract as wire;
use ahjo_desk_engine as desk;
use schemars::JsonSchema;

/// A command that names its desk.
pub(crate) trait OnDesk:
    TypedCommand<Output: JsonSchema> + JsonSchema + Send + 'static
{
    fn desk(&self) -> Option<&str>;
}

macro_rules! on_desk {
    ($($command:ty),*) => {$(
        impl OnDesk for $command {
            fn desk(&self) -> Option<&str> {
                self.desk.as_deref()
            }
        }
    )*};
}

impl OnDesk for wire::AskCheck {
    fn desk(&self) -> Option<&str> {
        self.ask.desk.as_deref()
    }
}

on_desk!(
    wire::AskCreate,
    wire::AskAnswer,
    wire::AskShow,
    wire::AskList,
    wire::AskEnd
);

pub(crate) fn draft(asked: wire::AskCreate) -> desk::Draft {
    desk::Draft {
        bead: asked.bead,
        kind: asked.kind,
        title: asked.title,
        question: asked.question,
        recommend: asked.recommend,
        project: asked.project,
        asked_by: asked.asked_by,
        // What finds a session without its name is refused as such.
        session: (asked.session.is_some() || asked.tmux.is_some()).then(|| desk::Session {
            name: asked.session.unwrap_or_default(),
            tmux: asked.tmux.map(|tmux| desk::Tmux {
                socket: tmux.socket,
                id: tmux.id,
                created: tmux.created,
                pane: tmux.pane,
            }),
        }),
        options: (asked.options.into_iter())
            .map(|option| desk::DraftChoice {
                name: option.name,
                why: option.why,
            })
            .collect(),
    }
}

pub(crate) fn answer(asked: wire::AskAnswer, user: &str) -> desk::DraftAnswer {
    desk::DraftAnswer {
        round: asked.round,
        by: user.to_owned(),
        via: asked.via,
        verdict: match asked.verdict {
            wire::Verdict::Accept => desk::Verdict::Accept,
            wire::Verdict::SendBack => desk::Verdict::SendBack,
            wire::Verdict::Pick => desk::Verdict::Pick,
            wire::Verdict::Acknowledge => desk::Verdict::Acknowledge,
            wire::Verdict::Reject => desk::Verdict::Reject,
            wire::Verdict::Marks => desk::Verdict::Marks,
            wire::Verdict::Elsewhere => desk::Verdict::Elsewhere,
        },
        options: asked.options,
        comment: asked.comment,
    }
}

pub(crate) fn end(how: wire::End) -> desk::End {
    match how {
        wire::End::Close => desk::End::Close,
        wire::End::Withdraw => desk::End::Withdraw,
        wire::End::Drop => desk::End::Drop,
    }
}

pub(crate) fn status(status: desk::Status) -> wire::Status {
    match status {
        desk::Status::Open => wire::Status::Open,
        desk::Status::Answered => wire::Status::Answered,
        desk::Status::Closed => wire::Status::Closed,
        desk::Status::Withdrawn => wire::Status::Withdrawn,
        desk::Status::Dropped => wire::Status::Dropped,
    }
}

pub(crate) fn line(ask: desk::Ask) -> wire::AskLine {
    wire::AskLine {
        says: ask.says(),
        id: ask.id,
        bead: ask.bead,
        status: status(ask.now.status),
        round: ask.now.number,
        kind: ask.now.posted.kind,
        revision: ask.revision,
        updated_at: ask.now.updated_at,
    }
}

pub(crate) fn ask(ask: desk::Ask) -> wire::Ask {
    wire::Ask {
        says: ask.says(),
        id: ask.id,
        bead: ask.bead,
        now: round(ask.now),
        revision: ask.revision,
        history: ask.history.into_iter().map(round).collect(),
    }
}

fn round(round: desk::Round) -> wire::Round {
    let posted = round.posted;
    let (session, tmux) = match posted.session {
        Some(session) => (Some(session.name), session.tmux),
        None => (None, None),
    };
    wire::Round {
        round: round.number,
        kind: posted.kind,
        status: status(round.status),
        title: posted.title,
        question: posted.question,
        recommend: posted.recommend,
        project: posted.project,
        asked_by: posted.asked_by,
        session,
        tmux: tmux.map(|tmux| wire::Tmux {
            socket: tmux.socket,
            id: tmux.id,
            created: tmux.created,
            pane: tmux.pane,
        }),
        options: (posted.options.into_iter())
            .map(|option| wire::Choice {
                name: option.name,
                why: option.why,
            })
            .collect(),
        answer: round.answer.map(|answer| wire::Answer {
            words: answer.words(),
            by: answer.by,
            via: answer.via,
            verdict: match answer.verdict {
                desk::Verdict::Accept => wire::Verdict::Accept,
                desk::Verdict::SendBack => wire::Verdict::SendBack,
                desk::Verdict::Pick => wire::Verdict::Pick,
                desk::Verdict::Acknowledge => wire::Verdict::Acknowledge,
                desk::Verdict::Reject => wire::Verdict::Reject,
                desk::Verdict::Marks => wire::Verdict::Marks,
                desk::Verdict::Elsewhere => wire::Verdict::Elsewhere,
            },
            options: answer.options,
            comment: answer.comment,
            at: answer.at,
        }),
        created_at: round.posted_at,
        updated_at: round.updated_at,
    }
}
