//! What came of words sent to a session (`session_send`) that failed: whether
//! they may be there all the same, and how the user is told.

use ahjo_core::{Error, unanswered};

use crate::{HALF_WRITTEN, NOT_SUBMITTED};

/// Whether the words may be in the session though `error` came back. Sent
/// again they could stand there twice, so only the user does that.
pub fn may_be_there(error: &Error) -> bool {
    error.code == NOT_SUBMITTED || unanswered::may_have_arrived(error)
}

/// Whether the node is too old to keep words for an agent out of a shell. It
/// refuses what it does not know, and sends nothing. Sent without `agent_only`
/// they would run in the shell.
fn is_from_older_node(error: &Error) -> bool {
    // What it does accept is listed after what it does not.
    let refused = error.message.split("; accepted fields").next();
    error.code == "invalid_argument" && refused.is_some_and(|names| names.contains("agent_only"))
}

/// What the user is told of words for `session` that failed with `error`. With
/// `may_be_there_already`, from an earlier send, this failure does not take
/// them away.
pub fn said(session: &str, error: &Error, may_be_there_already: bool) -> String {
    let why = &error.message;
    if error.code == NOT_SUBMITTED {
        // The node says what is in the pane and to look there.
        format!("{session} may have it: {why}")
    } else if may_be_there(error) {
        format!("{session} may have got it, but no answer came: look there before sending it again")
    } else if may_be_there_already && why.contains(HALF_WRITTEN) {
        // The node's advice, to send again once that is gone, would have them
        // there twice.
        format!(
            "Not sent again: an unsent message already stands in {session}'s pane, probably this \
             one. Look there first"
        )
    } else if may_be_there_already {
        format!("{session} may have it from before. It was not sent again: {why}")
    } else if is_from_older_node(error) {
        format!(
            "{session} did not get it: its node is older than this app and cannot keep it out of \
             a shell. Upgrade Ahjo there"
        )
    } else {
        format!("{session} did not get it: {why}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{COMMAND_FAILED, NO_AGENT, PANE_INPUT_BLOCKED};

    #[test]
    fn a_failed_send_says_whether_its_words_may_be_there() {
        let old = "unknown arguments: agent_only; accepted fields: session, text";
        let new = "unknown arguments: stray; accepted fields: session, text, agent_only";
        let got = "alpha may have got it, but no answer came: look there before sending it again";
        let too_old = "alpha did not get it: its node is older than this app and cannot keep it \
                       out of a shell. Upgrade Ahjo there";
        let not = "alpha did not get it: why";
        let strange = format!("alpha did not get it: {new}");
        for (code, message, there, words) in [
            // The node's own.
            (PANE_INPUT_BLOCKED, "why", false, not),
            (NO_AGENT, "why", false, not),
            (NOT_SUBMITTED, "why", true, "alpha may have it: why"),
            (COMMAND_FAILED, "why", false, not),
            ("invalid_argument", old, false, too_old),
            ("invalid_argument", new, false, strange.as_str()),
            // The app's, for a request without an answer.
            (unanswered::CLOSED, "why", false, not),
            (unanswered::UNREACHABLE, "why", false, not),
            (unanswered::UNANSWERED, "why", true, got),
            (unanswered::INVALID_RESPONSE, "why", true, got),
        ] {
            let error = Error::new(code, message);
            assert_eq!(may_be_there(&error), there, "{error}");
            assert_eq!(said("alpha", &error, false), words, "{error}");
            // Once they may be there, no later failure says they are not.
            let again = said("alpha", &error, true);
            assert!(again.starts_with("alpha may have "), "{again}");
        }
        let drafted = format!("the user has a {HALF_WRITTEN}. Send again once it is gone");
        let again = said("alpha", &Error::new(PANE_INPUT_BLOCKED, drafted), true);
        assert_eq!(
            again,
            "Not sent again: an unsent message already stands in alpha's pane, probably this one. \
             Look there first"
        );
    }
}
