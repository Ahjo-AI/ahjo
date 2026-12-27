//! OLD USER GATES: the words older relays and runs hold for a gate the user
//! decided. No new relay or run has one. Kept only to read those; ahjo-88tt.20
//! converts them and removes this file, [`crate::GateKind::User`],
//! [`crate::UserChannel`] and the engine's `old_user_gates`.

/// The event with which such a gate asked the user.
pub const ASKED: &str = "user_input_requested";
/// The event that holds the user's answer.
pub const ANSWERED: &str = "user_verdict_recorded";

/// The seq of the ask an answer, or the verdict it led to, names.
pub fn asked_seq(data: &serde_json::Map<String, serde_json::Value>) -> Option<u64> {
    data.get("requested_seq")
        .and_then(serde_json::Value::as_u64)
        .filter(|seq| *seq > 0)
}
