#!/bin/sh
# Ahjo Swarm for this Linux machine, from the Ahjo node at {{NODE}}
# (Ahjo {{VERSION}}). In a terminal:
#
#   curl -fsS {{NODE}}/install.sh | sh
#
# It fetches ahjo from that node, checks it against the SHA-256 the node
# gave with this script, and runs ahjo install --follow {{NODE}}, which
# installs the node's build here as a systemd user unit and keeps this
# machine on the node's build from then on (docs/other-machines.md). Flags
# after `sh -s --` go to ahjo install. No administrator rights.
#
# It stops at the first problem with the fix named, with the exit codes of
# the release's install.sh (bin/ahjo/install.sh):
#   5  lingering is off (outside WSL), so the node would stop at logout
#   6  the node handed out nothing
#   7  ahjo arrived damaged; nothing was installed
# and otherwise ahjo install's own.
set -eu
node='{{NODE}}'
sum='{{SHA256}}'
# die <exit code> <what is wrong> [<the fix>]
die() {
	printf 'install.sh: error: %s\n' "$2" >&2
	[ -z "${3-}" ] || printf 'install.sh: fix: %s\n' "$3" >&2
	exit "$1"
}
# The node runs as a systemd user unit, which off WSL must outlive the
# user's logins (lingering), or it stops serving and updating at logout.
user=$(id -un)
case $(uname -r) in
*[Mm]icrosoft* | *WSL*) ;;
*)
	linger=$(loginctl show-user "$user" --property=Linger --value 2>/dev/null || true)
	[ "$linger" = yes ] || die 5 "lingering is off for $user, so the node would stop when $user logs out" \
		"loginctl enable-linger $user (as $user; some machines want it from root), then run this again"
	;;
esac
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
curl -fsS --proto =http --max-redirs 0 -o "$dir/ahjo" "$node/apps/linux/ahjo" ||
	die 6 "could not download ahjo from $node; nothing was installed" \
		"check that the node runs and this machine reaches it, then run this again"
got=$(sha256sum "$dir/ahjo" | cut -d ' ' -f 1)
[ "$got" = "$sum" ] ||
	die 7 "ahjo arrived damaged (its SHA-256 is not the node's); nothing was installed" "run this again"
chmod 755 "$dir/ahjo"
"$dir/ahjo" install --follow "$node" "$@"
