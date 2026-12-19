//! What `ahjo install` meets on a machine, faked for the tests that run it
//! (`install.rs`, `install_script.rs`): `systemctl` and the node's address.

use std::net::{Ipv4Addr, SocketAddr, TcpListener};

/// `systemctl --user` for one scratch folder: calls go to `calls`, a
/// started unit's process id to `<unit>.pid`, its output to `<unit>.log`.
/// With a file `show-fails` there, `show` fails as systemd's bus does.
/// With a file `watch` naming a path, each call notes in `seen` the
/// command and what that path holds. With a file `offline` there, systemd
/// is not running (as in WSL without it): the user manager does not answer
/// and the system says `offline`; with `no-user-manager`, only the user
/// manager does not answer. With a file `<unit>.restart-fails`, restarting
/// that unit fails and leaves it as it was, and with `<unit>.stop-fails` so
/// does stopping it; a script `<unit>.on-stop` runs after that unit's
/// process has stopped. With a file `<unit>.restarts`, a process of that
/// unit that ended without being stopped is started again, as
/// `Restart=on-failure` does: `is-active` says `activating` meanwhile,
/// as systemd does through `RestartSec`, and starts it.
pub const FAKE_SYSTEMCTL: &str = r#"#!/bin/sh
echo "$*" >> "$FAKE_SYSTEMD/calls"
# With a file `watch` naming a path, each call notes what that path holds.
[ -f "$FAKE_SYSTEMD/watch" ] && echo "$2 $(cat "$(cat "$FAKE_SYSTEMD/watch")" 2>/dev/null)" >> "$FAKE_SYSTEMD/seen"
if [ "$1" = is-system-running ]; then
  [ -e "$FAKE_SYSTEMD/offline" ] && { echo offline; exit 1; }
  echo running; exit 0
fi
[ "$1" = --user ] || { echo "fake systemctl: only --user" >&2; exit 2; }
if [ -e "$FAKE_SYSTEMD/offline" ] || [ -e "$FAKE_SYSTEMD/no-user-manager" ]; then
  echo "Failed to connect to bus: No such file or directory" >&2; exit 1
fi
shift
command=$1
shift
while [ "${1#--}" != "$1" ]; do shift; done
service=$1
pidfile="$FAKE_SYSTEMD/$service.pid"
running() { [ -f "$pidfile" ] && kill -0 "$(cat "$pidfile")" 2>/dev/null; }
start() {
  line=$(sed -n 's/^ExecStart=//p' "$FAKE_SYSTEMD_UNITS/$service")
  eval "set -- $line"
  setsid "$@" >> "$FAKE_SYSTEMD/$service.log" 2>&1 < /dev/null &
  echo $! > "$pidfile"
}
stop() {
  if running; then
    pid=$(cat "$pidfile")
    kill "$pid"
    while kill -0 "$pid" 2>/dev/null; do sleep 0.05; done
  fi
  rm -f "$pidfile"
}
case $command in
  daemon-reload|show-environment) ;;
  enable) touch "$FAKE_SYSTEMD/$service.enabled" ;;
  disable) rm -f "$FAKE_SYSTEMD/$service.enabled" ;;
  start) running || start ;;
  restart)
    if [ -e "$FAKE_SYSTEMD/$service.restart-fails" ]; then echo "Job for $service failed." >&2; exit 1; fi
    stop; start ;;
  stop)
    if [ -e "$FAKE_SYSTEMD/$service.stop-fails" ]; then echo "Failed to stop $service." >&2; exit 1; fi
    stop
    if [ -f "$FAKE_SYSTEMD/$service.on-stop" ]; then sh "$FAKE_SYSTEMD/$service.on-stop"; fi ;;
  is-active)
    if running; then echo active
    elif [ -f "$pidfile" ] && [ -e "$FAKE_SYSTEMD/$service.restarts" ]; then start; echo activating; exit 3
    else echo inactive; exit 3; fi ;;
  show)
    [ -e "$FAKE_SYSTEMD/show-fails" ] && { echo "Failed to connect to bus" >&2; exit 1; }
    if running; then cat "$pidfile"; else echo 0; fi ;;
  *) echo "fake systemctl: no $command" >&2; exit 1 ;;
esac
"#;

/// An address for a machine's node that nothing else listens on. The port
/// is free when chosen but nothing holds it until the node starts, and on
/// 127.0.0.1 another test's node could take it meanwhile; then this node
/// fails to listen while that one, at the same version, passes install's
/// health check. So each test process listens on a loopback address of its
/// own, from its process id (Linux routes all of 127.0.0.0/8 to loopback),
/// and its machines never share a port.
pub fn own_address() -> SocketAddr {
    static GIVEN: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());
    let [_, high, mid, low] = std::process::id().to_be_bytes();
    // pid_max is at most 2^22, so the second octet stays within 1..=64 and
    // never names 127.0.0.1.
    let ip = Ipv4Addr::new(127, 1 + high, mid, low);
    let mut given = GIVEN.lock().unwrap();
    loop {
        let address = TcpListener::bind((ip, 0)).unwrap().local_addr().unwrap();
        if !given.contains(&address.port()) {
            given.push(address.port());
            return address;
        }
    }
}
