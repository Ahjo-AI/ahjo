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
set -eu
node='{{NODE}}'
sum='{{SHA256}}'
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
curl -fsS --proto =http --max-redirs 0 -o "$dir/ahjo" "$node/apps/linux/ahjo"
got=$(sha256sum "$dir/ahjo" | cut -d ' ' -f 1)
if [ "$got" != "$sum" ]; then
  echo "Nothing was installed: ahjo arrived damaged (its SHA-256 is not the node's). Run the line again." >&2
  exit 1
fi
chmod 755 "$dir/ahjo"
"$dir/ahjo" install --follow "$node" "$@"
