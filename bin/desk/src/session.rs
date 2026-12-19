//! The tmux session this command runs in: where the user's answer is told.

use std::process::Command;

use ahjo_desk_contract::Tmux;

const HERE: &str = "#{socket_path}\t#{session_id}\t#{session_created}\t#{session_name}\t#{pane_id}";

/// Its name, and what finds it once it is renamed; neither outside tmux.
/// `DESK_SESSION` names another session, by name only.
pub fn here() -> (Option<String>, Option<Tmux>) {
    let set = |name| std::env::var(name).ok().filter(|value| !value.is_empty());
    if let Some(named) = set("DESK_SESSION") {
        return (Some(named), None);
    }
    let Some(tmux) = set("TMUX") else {
        return (None, None);
    };
    // `TMUX` is "socket,pid,session": the server this runs under.
    let mut command = Command::new("tmux");
    command.args(["-S", tmux.split(',').next().unwrap_or_default()]);
    command.args(["display-message", "-p"]);
    if let Some(pane) = set("TMUX_PANE") {
        command.args(["-t", &pane]);
    }
    let Ok(said) = command.arg(HERE).output() else {
        return (None, None);
    };
    let said = String::from_utf8_lossy(&said.stdout);
    let fields: Vec<&str> = said.trim_end_matches('\n').split('\t').collect();
    let [socket, id, created, name, pane] = fields[..] else {
        return (None, None);
    };
    if name.is_empty() {
        return (None, None);
    }
    let found = created.parse().ok().map(|created| Tmux {
        socket: socket.into(),
        id: id.into(),
        created,
        pane: pane.into(),
    });
    (Some(name.into()), found)
}
