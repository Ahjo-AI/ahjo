#!/usr/bin/env bash
# One step inside the clean Ubuntu on a GitHub Windows machine (ahjo-ssz1.18, .22).
set -uo pipefail
export PATH=$HOME/.local/bin:$PATH
dist=$2; out=$3
node=http://127.0.0.1:7300
export AHJO_RELEASES=file://$HOME/releases
t0=$(date +%s.%N)
pass() { echo "PASS $1: $2"; }
fail() { echo "FAIL $1: $2"; echo "$1: $2" >>"$out/failed.txt"; }
took() { awk -v a="$t0" -v b="$(date +%s.%N)" 'BEGIN{printf "%.1f s",b-a}'; }
case $1 in
root)
  useradd -m -s /bin/bash stranger
  printf '\n[user]\ndefault=stranger\n' >>/etc/wsl.conf; cat /etc/wsl.conf
  apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq tmux git curl >/dev/null 2>&1
  tmux -V; git --version ;;
libs)
  DEBIAN_FRONTEND=noninteractive apt-get install -y libxkbcommon0 libxkbcommon-x11-0 libxcb1 libxcb-xkb1 2>&1 | tail -5
  # Only the check's own eyes; the app does not need them.
  DEBIAN_FRONTEND=noninteractive apt-get install -y -qq x11-utils x11-apps >/dev/null 2>&1 ;;
before)
  id; cat /etc/os-release | head -2; uname -r
  echo "DISPLAY=${DISPLAY:-} WAYLAND_DISPLAY=${WAYLAND_DISPLAY:-} XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-}"
  ls -la /mnt/wslg /tmp/.X11-unix "${XDG_RUNTIME_DIR:-/run/user/$(id -u)}" 2>&1
  systemctl is-system-running
  systemctl --user status 2>&1 | head -5
  mkdir -p "$HOME/releases/latest/download" "$HOME/releases/download/v0.1.1"
  cp "$dist"/* "$HOME/releases/latest/download/"; cp "$dist"/* "$HOME/releases/download/v0.1.1/" ;;
swarm-no-bd)
  sh "$HOME/releases/latest/download/install.sh"; echo "exit $?" ;;
bd)
  # Its download fails now and then on GitHub's machines, for the shared limit on requests.
  for n in 1 2 3 4 5; do curl -fsSL https://raw.githubusercontent.com/gastownhall/beads/main/scripts/install.sh | bash 2>&1 | tail -4; bd --version && break; sleep 20; done ;;
swarm)
  sh "$HOME/releases/latest/download/install.sh"; c=$?
  [ $c = 0 ] && pass install "install.sh took $(took)" || fail install "exit $c" ;;
more)
  git config --global user.name Stranger; git config --global user.email stranger@example.com
  for p in desk brain; do sh "$HOME/releases/latest/download/install.sh" $p; c=$?; [ $c = 0 ] && pass "install-$p" "install.sh $p" || fail "install-$p" "exit $c"; done
  desk ask --bead lamps-1 --kind decide --title "Which wood for the lamp?" --question "The lamp by the gate needs a new post. Which wood should it be?" --option "Oak — it lasts outdoors" --option "Ash — it is lighter" --recommend "Oak, as it stands in the rain."
  ahjo installed ;;
node-session)
  # as the app does it: the node starts the session, not this terminal
  mkdir -p ~/work; ahjo session launch "$HOME/work" --harness shell --name keep; ahjo session list
  ps -eo pid,cgroup,args | grep '[t]mux'; uptime -s ;;
node-kept)
  uptime -s; ahjo session list | tee "$out/kept.txt"
  grep -q keep "$out/kept.txt" && pass session-kept "the node's session is there" || fail session-kept "gone" ;;
session)
  tmux new-session -d -s keep 'sleep 9999' && tmux ls ;;
kept)
  tmux ls && pass session-kept "the tmux session is there" || fail session-kept "gone"
  uptime -s ;;
state)
  ahjo version; systemctl --user is-active ahjo.service
  systemctl --user show ahjo.service -p ActiveEnterTimestamp; uptime -s
  curl -fsS -m 10 $node/api/health && pass node-answers "$node" || fail node-answers "$node" ;;
view)
  # waits until an app is connected to the node
  for _ in $(seq 1 90); do
    ahjo view show --json >"$out/view.json" 2>&1 && grep -q '"' "$out/view.json" && ! grep -q -E '"error"|"apps": \[\]' "$out/view.json" && { pass app-connects "after $(took): $(head -c 400 "$out/view.json")"; exit; }
    sleep 1
  done
  fail app-connects "$(head -c 400 "$out/view.json")" ;;
app)
  # as a person types it in the terminal
  exec "${4}" >"$out/$4-wsl.log" 2>&1 ;;
windows)
  xwininfo -root -tree 2>&1 | head -30; ps -eo pid,etime,rss,args | grep -E 'ahjo|desk|brain|weston' | grep -v grep ;;
hand-out)
  ahjo upgrade --windows-apps "$dist"; c=$?
  [ $c = 0 ] && pass hand-out "ahjo upgrade --windows-apps" || fail hand-out "exit $c" ;;
no-display)
  env -u DISPLAY -u WAYLAND_DISPLAY timeout 20 ahjo-swarm; echo "exit $?" ;;
esac
