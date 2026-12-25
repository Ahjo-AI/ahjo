#!/bin/sh
# Install Ahjo Swarm, or Ahjo Desk or Ahjo Brain alone, on this Linux machine from a GitHub
# release. Attached to every release; run it as the user who will use Ahjo:
#
#   curl -fsSL https://github.com/Ahjo-AI/ahjo/releases/latest/download/install.sh | sh
#   wget -qO- https://github.com/Ahjo-AI/ahjo/releases/latest/download/install.sh | sh
#
# and for Ahjo Desk or Ahjo Brain alone, with "| sh -s -- desk" or
# "| sh -s -- brain" at the end.
#
# A person or their coding agent runs it unchanged: it asks nothing, prints
# one line per step and stops at the first problem with the fix named. The
# exit codes and options are in usage() below (sh install.sh --help).
#
# The release's archive holds ahjo-<version>-x86_64-linux/ with ahjo,
# ahjo-swarm, desk, ahjo-desk, brain, ahjo-brain and brain-model/, what Brain
# searches by meaning with; SHA256SUMS lists every asset (ahjo-ssz1.2.1).
# ahjo install puts Swarm's, Desk's or Brain's in ~/.local/bin and starts Swarm's node
# or Desk's server as a systemd user unit.
#
# For a trial against a release of one's own, AHJO_RELEASES names another
# releases folder laid out as GitHub's (<base>/download/v<version>/<file> and
# <base>/latest/download/<file>), at https:// or file://.

set -eu

# The repository whose releases this installs; moving it changes this line
# (and the example lines above).
repo=Ahjo-AI/ahjo

usage() {
	cat <<'EOF'
usage: install.sh [desk [NAME] [--backup FOLDER] | brain [NAME]] [--version X.Y.Z]
Install Ahjo Swarm (ahjo and the ahjo-swarm app) into ~/.local/bin from a
release, and start this machine's node as a systemd user unit (ahjo install).
Linux on x86_64, WSL included. Needs tmux, git, bd (Beads), curl or wget, tar
and sha256sum; gh, claude and codex are used when present.

  desk        install Ahjo Desk instead: the desk command, the ahjo-desk app
              and a desk server as a systemd user unit (ahjo install desk),
              with ahjo to upgrade and remove them. It needs no Swarm, tmux,
              git or bd; it goes beside Swarm where that is installed.
              NAME: the desk server's, such as grove (default main)
  --backup    FOLDER: with desk, one that desk backup made. The new desk server
              gets its name (unless NAME is given), questions, answers and
              settings, but not its address or its connection to a brain; one
              that is already here is never written over

  brain       install Ahjo Brain instead: the brain command, the ahjo-brain app,
              what it searches by meaning with (about 59 MB) and a brain
              server as a systemd user unit (ahjo install brain), with ahjo to
              upgrade and remove them. It needs git, but no Swarm, tmux or bd.
              NAME: the brain server's (default main)

The archive is checked against the SHA256SUMS of the same release, both
fetched over HTTPS from GitHub, so this first install trusts HTTPS and GitHub.
With gh signed in, the build's GitHub attestation is checked as well. ahjo
upgrade later refuses a release whose signature does not match.

  --version   X.Y.Z (or vX.Y.Z): this release instead of the latest
  --help      this text

Exit codes:
  0  installed (or already installed)
  1  something else failed; the message says what
  2  the command line was wrong
  3  this machine or account cannot run Ahjo: not Linux, not x86_64, or root
  4  a required program is missing: tmux, git, bd, curl or wget, tar, sha256sum
     (for desk: curl or wget, tar, sha256sum; for brain: git as well)
  5  systemd user services are not available: WSL without systemd, no user
     manager, or lingering off
  6  the download failed: no network, or no such release
  7  the download did not check out (checksum or attestation); nothing was
     installed
  8  ahjo install failed; its message says why
EOF
}

say() { printf 'install.sh: %s\n' "$*"; }
warn() { printf 'install.sh: warning: %s\n' "$*" >&2; }
# die <exit code> <what is wrong> [<the fix>]
die() {
	code=$1
	printf 'install.sh: error: %s\n' "$2" >&2
	[ -z "${3-}" ] || printf 'install.sh: fix: %s\n' "$3" >&2
	exit "$code"
}
have() { command -v "$1" >/dev/null 2>&1; }

# Fetches URL $1 into file $2 over the releases' own scheme only.
fetch() {
	if have curl; then
		curl --proto "=$scheme" --tlsv1.2 -fsSL --retry 3 -o "$2" "$1"
	elif [ "$scheme" = https ]; then
		wget -q --https-only --tries=3 -O "$2" "$1"
	else
		die 4 "a file:// release needs curl" "install curl, or use an https:// release"
	fi
}

check_machine() {
	system=$(uname -s)
	[ "$system" = Linux ] || die 3 "$title installs on Linux (and WSL); this is $system" \
		"on Windows, set up WSL and run this inside it"
	kernel=$(uname -r)
	case $kernel in
	*[Mm]icrosoft* | *WSL*) wsl=yes where="Linux (WSL)" ;;
	*) wsl=no where=Linux ;;
	esac
	machine=$(uname -m)
	case $machine in
	x86_64 | amd64) ;;
	aarch64 | arm64 | armv*)
		die 3 "$title is built for x86_64 only, and this $where machine is $machine" \
			"use an x86_64 machine (on Windows on ARM, WSL is ARM as well); there is no ARM build"
		;;
	*) die 3 "$title is built for x86_64 only, and this $where machine is $machine" \
		"use an x86_64 machine" ;;
	esac
	user=$(id -un)
	[ "$(id -u)" != 0 ] || die 3 "this runs as root; Ahjo installs for one user, into their home" \
		"run it as the user who will use Ahjo, without sudo"
	[ -n "${HOME-}" ] && [ -d "$HOME" ] || die 3 "HOME is not set to a folder" "run it from the user's own login"
	say "machine: $where on $machine, user $user"
}

check_programs() {
	missing=
	required='tar sha256sum'
	case $product in
	desk) ;;
	# A brain keeps its history in Git.
	brain) required="git $required" ;;
	*) required="tmux git bd $required" ;;
	esac
	for program in $required; do
		have "$program" || missing="$missing $program"
	done
	have curl || have wget || missing="$missing curl"
	[ -n "$missing" ] || {
		say "required programs: $(echo "$required" | sed 's/ /, /g') and $(have curl && echo curl || echo wget) found"
		return
	}
	for program in $missing; do
		case $program in
		bd) fix="install Beads (bd), which keeps Ahjo's work items: https://github.com/gastownhall/beads#installation; if its install script says bd is not in PATH, bd is installed: run export PATH=\"\$HOME/.local/bin:\$PATH\"" ;;
		*) fix="install it, on Ubuntu or Debian: sudo apt-get install -y $program" ;;
		esac
		printf 'install.sh: error: %s is missing\ninstall.sh: fix: %s\n' "$program" "$fix" >&2
	done
	die 4 "required programs are missing:$missing; nothing was installed"
}

# The node, or Desk's server, runs as a systemd user unit, so the user's systemd must answer,
# and off WSL it must outlive the user's logins (lingering).
check_systemd() {
	if ! have systemctl || ! systemctl --user show-environment >/dev/null 2>&1; then
		booted=$(systemctl is-system-running 2>/dev/null || true)
		if [ "$wsl" = yes ] && { ! have systemctl || [ "$booted" = offline ] || [ -z "$booted" ]; }; then
			printf '%s\n' \
				"install.sh: error: systemd is off in this WSL distribution, and $title runs as a systemd user unit" \
				"install.sh: fix: turn systemd on, then run this again (step 1 needs root):" \
				"  1. in WSL, add these two lines to /etc/wsl.conf: sudo nano /etc/wsl.conf" \
				"       [boot]" \
				"       systemd=true" \
				"  2. in Windows, in PowerShell: wsl --shutdown" \
				"  3. open your WSL terminal again" >&2
			exit 5
		fi
		die 5 "systemctl --user does not reach $user's systemd, where $title runs" \
			"log in as $user directly (a desktop, ssh or, from root, machinectl shell $user@), not through su or sudo, and run this again"
	fi
	if [ "$wsl" = no ]; then
		linger=$(loginctl show-user "$user" --property=Linger --value 2>/dev/null || true)
		[ "$linger" = yes ] || die 5 "lingering is off for $user, so $title would stop when $user logs out" \
			"loginctl enable-linger $user (as $user; some machines want it from root), then run this again"
	fi
	say "systemd: $user's user manager answers$([ "$wsl" = no ] && echo ", lingering on")"
}

check_optional() {
	if [ "$product" = brain ]; then
		# Without them the server names the account.
		if ! git config --get user.name >/dev/null 2>&1 || ! git config --get user.email >/dev/null 2>&1; then
			warn "Git has no name and address set for you. Ahjo Brain works without them, and the history of its pages then goes, for what is missing, by what this machine calls you, such as $user; to set them: git config --global user.name 'Your Name'; git config --global user.email you@example.com"
		fi
		have claude || have codex || warn "neither claude nor codex is on PATH; Ahjo Brain works without them, but brain ask needs one to answer (then run this again so the server's PATH has it)"
		return
	fi
	if [ "$product" = desk ]; then
		if ! have ffmpeg || ! have ffprobe; then
			warn "ffmpeg is not on PATH; Ahjo Desk works without it, but does not prepare clips for the phone. On Ubuntu or Debian: sudo apt-get install -y ffmpeg"
		fi
		return
	fi
	for program in gh claude codex; do
		have "$program" || warn "$program is not on PATH; Ahjo works without it and uses it once it is (then run this again so the node's PATH has it)"
	done
}

# Sets version and archive from the release's SHA256SUMS, fetched to $sums.
choose_release() {
	if [ -n "$wanted" ]; then
		url="$releases/download/v$wanted/SHA256SUMS"
	else
		url="$releases/latest/download/SHA256SUMS"
	fi
	fetch "$url" "$sums" || die 6 "could not download $url" \
		"check the network$([ -n "$wanted" ] && echo ", and that release v$wanted exists: $releases")"
	# sha256sum's own lines: <64 hex>, two spaces (or space star), the file.
	names=$(awk '$1 ~ /^[0-9a-fA-F]+$/ && length($1) == 64 { f = $2; sub(/^\*/, "", f); print f }' "$sums" |
		grep -E '^ahjo-[0-9A-Za-z.+-]+-x86_64-linux\.tar\.gz$' || true)
	[ -n "$names" ] && [ "$(printf '%s\n' "$names" | wc -l)" -eq 1 ] ||
		die 7 "$url does not name one Linux archive; nothing was installed" \
			"report it at https://github.com/$repo/issues"
	archive=$names
	version=${archive#ahjo-}
	version=${version%-x86_64-linux.tar.gz}
	[ -z "$wanted" ] || [ "$version" = "$wanted" ] ||
		die 7 "release v$wanted's SHA256SUMS names $archive; nothing was installed" \
			"report it at https://github.com/$repo/issues"
	say "release: Ahjo $version ($archive)"
}

download() {
	url="$releases/download/v$version/$archive"
	fetch "$url" "$work/$archive" || die 6 "could not download $url" "check the network and run this again"
	expected=$(awk -v f="$archive" '{ g = $2; sub(/^\*/, "", g) } g == f { print tolower($1) }' "$sums")
	actual=$(sha256sum "$work/$archive" | cut -d ' ' -f 1)
	[ "$actual" = "$expected" ] ||
		die 7 "$archive does not match the release's SHA256SUMS (it is $actual, the sums say $expected); nothing was installed" \
			"run this again; if it fails the same way, report it at https://github.com/$repo/issues"
	if [ "$releases" = "https://github.com/$repo/releases" ]; then
		from="over HTTPS from github.com/$repo"
	else
		from="from $releases (AHJO_RELEASES)"
	fi
	say "checked: $archive matches the SHA256SUMS of release v$version, both fetched $from; this first install trusts HTTPS and GitHub, and ahjo upgrade later also checks the release's signature"
}

attest() {
	if ! have gh; then
		say "attestation: not checked, gh is not installed"
		return
	fi
	if ! gh auth status >/dev/null 2>&1; then
		warn "gh is not signed in, so the build's attestation was not checked; gh auth login, then run this again to check it"
		return
	fi
	if ! gh attestation verify "$work/$archive" --repo "$repo" \
		--signer-workflow "$repo/.github/workflows/release.yml" \
		--source-ref "refs/tags/v$version" </dev/null >"$work/attestation.log" 2>&1; then
		sed 's/^/  gh: /' "$work/attestation.log" >&2
		die 7 "gh attestation verify refused $archive: GitHub does not vouch that $repo's release workflow built it for v$version; nothing was installed" \
			"report it at https://github.com/$repo/issues, and do not install this file"
	fi
	say "attestation: gh confirms $repo's release workflow built $archive from tag v$version"
}

unpack() {
	mkdir "$work/x"
	tar -xzf "$work/$archive" -C "$work/x" || die 1 "could not unpack $archive"
	dir="$work/x/${archive%.tar.gz}"
	[ -x "$dir/ahjo" ] || die 7 "$archive holds no ${archive%.tar.gz}/ahjo; nothing was installed" \
		"report it at https://github.com/$repo/issues"
	case $product in
	desk) app=$dir/ahjo-desk programs='desk ahjo-desk' ;;
	brain) app=$dir/ahjo-brain programs='brain ahjo-brain' ;;
	*) app=$dir/ahjo-swarm programs=ahjo-swarm ;;
	esac
	for program in $programs; do
		[ -x "$dir/$program" ] || die 7 "$archive holds no ${archive%.tar.gz}/$program; nothing was installed" \
			"$([ "$product" = swarm ] || echo "Ahjo $version may be from before $title was released: leave out --version; otherwise ")report it at https://github.com/$repo/issues"
	done
	[ "$product" != brain ] || [ -f "$dir/brain-model/model.onnx" ] ||
		die 7 "$archive holds no ${archive%.tar.gz}/brain-model, which Ahjo Brain searches by meaning with; nothing was installed" \
			"report it at https://github.com/$repo/issues"
	if have ldd; then
		libraries=$(ldd "$app" 2>/dev/null | awk '/not found/ { printf "%s ", $1 }')
		[ -z "$libraries" ] ||
			warn "the app (${app##*/}) lacks ${libraries}to open a window; the rest works without it. On Ubuntu or Debian: sudo apt-get install -y libxkbcommon0 libxkbcommon-x11-0 libxcb1 libxcb-xkb1"
	fi
}

install_product() {
	# The unit keeps this PATH, so the node finds tmux, bd, the agent programs
	# and ahjo itself where this shell does, Desk's server ffmpeg and Brain's Git.
	case ":$PATH:" in
	*":$HOME/.local/bin:"*) on_path=yes ;;
	*) on_path=no PATH="$HOME/.local/bin:$PATH" ;;
	esac
	export PATH
	if [ "$product" = brain ]; then
		say "installing: ahjo install brain, into $HOME/.local/bin as a systemd user unit"
		"$dir/ahjo" install brain ${name:+"$name"} --app "$app" </dev/null || die 8 "ahjo install brain failed (above)" \
			"if another build of Ahjo Brain already runs here, ahjo upgrade --release $version replaces it"
		say "done: Ahjo Brain $version is installed; open the app with ahjo-brain, and an agent searches with brain search and writes with brain write (brain --help)"
	elif [ "$product" = desk ]; then
		say "installing: ahjo install desk, into $HOME/.local/bin as a systemd user unit"
		set -- install desk ${name:+"$name"} --app "$app"
		fix="if another build of Ahjo Desk already runs here, ahjo upgrade --release $version replaces it"
		[ -z "$backup" ] || {
			set -- "$@" --backup "$backup"
			fix="if a desk of that name is here already, give the new one another: install.sh desk NAME --backup '$backup'"
		}
		"$dir/ahjo" "$@" </dev/null || die 8 "ahjo install desk failed (above)" "$fix"
		say "done: Ahjo Desk $version is installed; open the app with ahjo-desk, and an agent asks with desk ask (desk --help)"
	else
		install_swarm
	fi
	[ "$on_path" = yes ] ||
		say "add $HOME/.local/bin to your shell's PATH to run ahjo by name: echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.profile"
	# A service does not keep a WSL distribution running, only a program
	# started from Windows does (ahjo-ssz1.18).
	case $product in desk | brain) stops="$title's server" ;; *) stops="the node and every session in it" ;; esac
	[ "$wsl" = no ] || printf '%s\n' \
		"install.sh: Windows stops this Linux about 15 seconds after its last terminal closes, and $stops with it. To keep it running, put these two lines in the file .wslconfig in your Windows user folder:" \
		"  [general]" \
		"  instanceIdleTimeout=-1" \
		"  then run wsl --update and wsl --shutdown in PowerShell, which ends everything running in WSL, and open your WSL terminal again. After a restart of Windows, open a WSL terminal once: that starts Linux and Ahjo with it."
	# Codex's workspace-write sandbox (--full-auto) refuses every connection,
	# those to 127.0.0.1 too, unless network_access is on (ahjo-ssz1.2.6).
	case $product in
	desk) server="Ahjo Desk" command=desk ;;
	brain) server="Ahjo Brain" command=brain ;;
	*) server="the node" command=ahjo ;;
	esac
	! have codex || printf '%s\n' \
		"install.sh: Codex in its workspace-write sandbox (--full-auto) cannot reach $server, so $command fails there. To let it, set network_access in ~/.codex/config.toml (add the table if it is not there):" \
		"  [sandbox_workspace_write]" \
		"  network_access = true" \
		"  Commands Codex runs in that sandbox can then reach the network too, not only $server."
}

install_swarm() {
	say "installing: ahjo install, into $HOME/.local/bin as the systemd user unit ahjo.service"
	"$dir/ahjo" install --app "$app" </dev/null || die 8 "ahjo install failed (above)" \
		"if another build of Ahjo already runs here, ahjo upgrade --release $version replaces it"
	say "done: Ahjo $version is installed; open the app with ahjo-swarm, or see ahjo help; ahjo area list says what else you can set up"
}

main() {
	wanted='' backup='' name=''
	product=swarm title="Ahjo Swarm"
	while [ $# -gt 0 ]; do
		case $1 in
		--version) [ $# -ge 2 ] || die 2 "--version needs a version, such as 0.1.0"
			wanted=$2
			shift 2 ;;
		--version=*) wanted=${1#--version=}
			shift ;;
		--backup) [ $# -ge 2 ] && [ -n "$2" ] || die 2 "--backup needs the folder desk backup made"
			backup=$2
			shift 2 ;;
		--backup=*) [ -n "${1#--backup=}" ] || die 2 "--backup needs the folder desk backup made"
			backup=${1#--backup=}
			shift ;;
		desk | brain) product=$1 title="Ahjo Desk"
			[ "$product" = desk ] || title="Ahjo Brain"
			shift
			# Its name may follow; ahjo says what one may be.
			case ${1-} in
			'' | -*) ;;
			*) name=$1
				shift ;;
			esac ;;
		-h | --help) usage
			exit 0 ;;
		*) usage >&2
			die 2 "unknown argument: $1" ;;
		esac
	done
	wanted=${wanted#v}
	case $wanted in
	*[!0-9A-Za-z.+-]*) die 2 "not a version: $wanted (such as 0.1.0)" ;;
	esac
	if [ -n "$backup" ]; then
		[ "$product" = desk ] || die 2 "--backup goes with desk: install.sh desk --backup FOLDER"
		[ -d "$backup" ] || die 2 "--backup $backup is not a folder here" "copy the folder desk backup made to this machine first"
	fi

	releases=${AHJO_RELEASES:-https://github.com/$repo/releases}
	releases=${releases%/}
	case $releases in
	https://*) scheme='https' ;;
	file://*) scheme='file' ;;
	*) die 2 "AHJO_RELEASES must be an https:// or file:// address, not $releases" ;;
	esac

	check_machine
	check_programs
	check_systemd
	check_optional

	work=$(mktemp -d "${TMPDIR:-/tmp}/ahjo-install.XXXXXX") || die 1 "could not make a scratch folder"
	trap 'rm -rf "$work"' EXIT
	trap 'exit 1' INT TERM HUP
	sums=$work/SHA256SUMS
	choose_release
	download
	attest
	unpack
	install_product
}

# Called last, so a download cut short runs nothing.
main "$@"
