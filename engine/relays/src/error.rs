pub(crate) fn io(error: std::io::Error) -> ahjo_core::Error {
    use std::io::ErrorKind;
    // An error with a code of its own keeps it.
    if let Some(own) = error
        .get_ref()
        .and_then(|e| e.downcast_ref::<ahjo_core::Error>())
    {
        return own.clone();
    }
    let code = match error.kind() {
        ErrorKind::NotFound => "not_found",
        ErrorKind::AlreadyExists => "conflict",
        ErrorKind::InvalidInput => "invalid_input",
        ErrorKind::InvalidData => "invalid_data",
        ErrorKind::PermissionDenied => "permission_denied",
        ErrorKind::Interrupted => "interrupted",
        ErrorKind::TimedOut => "timed_out",
        _ => "io",
    };
    ahjo_core::Error::new(code, error.to_string())
}

pub(crate) fn to_io(error: ahjo_core::Error) -> std::io::Error {
    use std::io::ErrorKind;
    let kind = match error.code.as_str() {
        "not_found" => ErrorKind::NotFound,
        "conflict" => ErrorKind::AlreadyExists,
        "invalid_input" => ErrorKind::InvalidInput,
        "invalid_data" => ErrorKind::InvalidData,
        "permission_denied" => ErrorKind::PermissionDenied,
        "interrupted" => ErrorKind::Interrupted,
        "timed_out" => ErrorKind::TimedOut,
        _ => ErrorKind::Other,
    };
    std::io::Error::new(kind, error.message)
}

/// Refuses a JSON file the relays keep beside the runs, `name` and `ending`
/// being what a person finds it by, without the parser's own words: they quote the file,
/// and a chat may read the refusal.
pub(crate) fn json(name: &str, ending: &str, error: &serde_json::Error) -> std::io::Error {
    let what = crate::fault::Fault::json(error.line(), error).what(name, ending);
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!("{what}. Repair it, or start a new run"),
    )
}
