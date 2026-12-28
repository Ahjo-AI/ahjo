<p align="center"><img src="docs/images/banner.jpg" alt="Two ravens fly out of a forge's sparks under the northern lights"></p>

# Ahjo

Ahjo (Forge) is a workspace for coding agents such as Claude Code and Codex.
They run in terminals, and once a few of them are working at once it gets
hard to tell which one is waiting for you, what each one changed and what
work is still open. Ahjo shows all of that in one native app. It also gives
your agents a command line that does everything the app does, so they can
use it too. It runs the agent programs you already have, signed in as you.

Ahjo is three apps with one look. Ahjo Swarm is where you run your agents.
Ahjo Brain is for exploring what you know. Ahjo Desk is where agents bring
you questions and pictures, and you answer. You can install Swarm today on
Linux or WSL. Desk and Brain can be installed from the first release after
0.1.0.

![Ahjo Swarm: three agents at work side by side in one window](docs/images/swarm-agents-working.gif)

<sub>The screenshots show made-up data, a small workshop that makes tide
clocks. The agents in them are scripted stand-ins for Claude Code and
Codex.</sub>

## <img src="bin/ahjo-swarm/assets/icon/ahjo-256.png" width="32" alt=""> Ahjo Swarm

Ahjo Swarm makes tmux sessions great.

Swarm is two programs. `ahjo` is a node that runs on the machine where your
agents work, and `ahjo-swarm` is the app. The node keeps your agents in tmux,
so they keep running when you close the app, restart the node or upgrade it.

- **Sessions.** Start an agent in a folder with a few keystrokes, and split
  the window to watch several at once. Each session shows its agent and its
  state. Swarm tells you when Claude Code or Codex finishes or needs you.
  Any other program that runs in a terminal works in a session too.
- **Files.** Browse, read and edit what your agents wrote. Swarm marks their
  uncommitted changes in the margin and opens pictures and 3D models in a
  viewer.
- **Issues.** See the open work across your projects, from
  [Beads](https://github.com/gastownhall/beads) stores and GitHub
  repositories.
- **Harness and saved agents.** See and edit the instructions, skills, hooks
  and settings an agent's program loads in a folder. Save a setup that works
  as a saved agent and start it again by name.
- **Relays.** Chain agents into a graph of steps. At each gate, code, a
  judge (an agent) or both decide whether the work passes. An agent starts
  a run, and you come back to the result.
- **Operations and Host.** Send prompts to sessions on a schedule, and keep
  an eye on the machine's services, disks and health.
- **Report.** Put a pin on anything in the window and write a line. Swarm
  files it as an issue in the project you choose, with the picture attached.

![Files: an agent's uncommitted change marked in the margin](docs/images/swarm-files-code.png)
<sub>Files, with an agent's uncommitted change marked in the margin.</sub>

![Issues: open work across two projects, with two months of activity](docs/images/swarm-issues.png)
<sub>Issues across two projects, with two months of activity above them.</sub>

![Relays: plan, build, a bench check a judge must pass, and a judge who looks over the dial](docs/images/swarm-relays.png)
<sub>A relay that plans and builds, then sends the work back until one judge
passes the bench check and another passes the dial.</sub>

![Report: a pin on a picture and the line that goes with it](docs/images/swarm-report-mode.png)
<sub>A report on a picture open in Files, with its pin and its line.</sub>

### The command line

Everything the app does, an agent can do with `ahjo <noun> <verb>`, such as
`ahjo session list`, `ahjo file read <path>` or `ahjo issue show <id>`.
`ahjo help` lists the node's commands, `ahjo <noun>` lists that noun's verbs,
and `--json` answers in JSON. The same commands are MCP tools. `ahjo mcp`
serves them over stdio, and the node serves them over HTTP at `/mcp/<area>`,
one per area. The skill in [`skills/ahjo`](skills/ahjo/SKILL.md) teaches an
agent to use them.

## <img src="bin/ahjo-brain/assets/icon/ahjo-brain-256.png" width="32" alt=""> Ahjo Brain

A map and a reader for notes kept as Markdown pages. Each page is a star,
grouped with the others on its subject. Open one to read it, with the pages
it links to and the pages that link to it. You can also search and edit,
and see what changed on the days you choose.

**From the first release after 0.1.0**, this installs Brain on Linux or WSL,
with or without Swarm. It needs Git, but neither tmux nor Beads:

```sh
curl -fsSL https://github.com/Ahjo-AI/ahjo/releases/latest/download/install.sh | sh -s -- brain
ahjo-brain       # the app
brain --help     # how an agent searches, reads and writes
```

It puts the `brain` command, the app and `ahjo` in `~/.local/bin` and starts
the brain's server as a systemd user service on `127.0.0.1:7330`. Search finds
pages by their words and by what they mean, with a small model that runs on
your machine. A new brain is an empty Git repository in
`~/.local/share/ahjo/brain/main/pages`. To use notes you already keep in Git,
name their folder in `~/.config/ahjo/brain/main.toml` and restart the service:

```toml
[brain]
pages = "~/notes"
```

`ahjo upgrade --release latest` updates it, and `ahjo uninstall brain`
removes it and keeps your pages. If Swarm 0.1.0 is installed here, upgrade it
first, since its `ahjo` does not know all of Brain or Desk.

![Ahjo Brain: a map of 79 pages as stars grouped by subject](docs/images/brain-map.png)
<sub>Ahjo Brain's map of a made-up set of 79 pages.</sub>

## <img src="bin/ahjo-desk/assets/icon/ahjo-desk-256.png" width="32" alt=""> Ahjo Desk

Agents bring you what needs your eye here, such as a question with options, a
picture, a video or a rendered page. You compare the options side by side,
mark what you see and answer in your own words. The answer goes back to the
agent that asked.

**From the first release after 0.1.0**, this installs Desk on Linux or WSL,
with or without Swarm. It needs neither tmux, Git nor Beads:

```sh
curl -fsSL https://github.com/Ahjo-AI/ahjo/releases/latest/download/install.sh | sh -s -- desk
ahjo-desk        # the app
desk --help      # how an agent asks
```

It puts the `desk` command, the app and `ahjo` in `~/.local/bin` and starts
the desk's server as a systemd user service on `127.0.0.1:7320`. `ahjo
upgrade --release latest` updates it, and `ahjo uninstall desk` removes it
and keeps your questions and answers. To move your desk to a
new machine, run `desk backup FOLDER` on the old one, copy the folder over and
install with `sh -s -- desk --backup FOLDER`. From then on answer on the new
one: the two do not follow each other.

![Ahjo Desk: an agent's question with two options side by side](docs/images/desk-compare.png)
<sub>An agent's question in Ahjo Desk, with its two options side by side.</sub>

## Getting started

Ahjo is early software, used every day by its author. One command installs
Swarm on Linux or WSL from a signed GitHub release, for you or your coding
agent to run. It needs tmux, Git and Beads, and says how to get any that are
missing. Windows apps are built by hand on Windows
([docs/other-machines.md](docs/other-machines.md)).

### Requirements

- Linux on x86_64, or WSL 2 on Windows, with systemd user services. If
  `systemctl --user status` answers, you have them. On Windows, run both the
  node and the app inside WSL 2.
  - WSL without systemd: add `[boot]` and `systemd=true` on two lines to
    `/etc/wsl.conf` (with sudo), run `wsl --shutdown` in PowerShell, and open
    your WSL terminal again.
  - WSL stops about 15 seconds after you close its last terminal, and the
    node and its sessions stop with it. To keep them running, put
    `[general]` and `instanceIdleTimeout=-1` on two lines in `.wslconfig` in
    your Windows user folder, run `wsl --update` and then
    `wsl --shutdown`, which ends everything running in WSL, and open your WSL
    terminal again. After Windows restarts, open one once to start the node.
  - Linux outside WSL: turn on lingering with `loginctl enable-linger`, so
    the node keeps running when you log out.
- tmux, Git and [Beads](https://github.com/gastownhall/beads#installation)
  (`bd`), the issue tracker Ahjo keeps its work in. On Debian or Ubuntu,
  `sudo apt-get install -y tmux git curl` gets the first two and curl; see
  Beads' page for `bd`. If Beads' install script ends with "not in PATH",
  `bd` is installed: run `export PATH="$HOME/.local/bin:$PATH"` and go on.
  The install also uses tar and sha256sum, which nearly every Linux has.
- Optional: `gh`, signed in, for GitHub issues and to check the build's
  attestation at install; Claude Code and Codex, for the agents Ahjo starts.

Other machines, Windows ones included, can use a node over a private
network. [docs/other-machines.md](docs/other-machines.md) says how. Nobody
has tried macOS yet.

### Install

Run this as the user who will use Ahjo, not as root:

```sh
curl -fsSL https://github.com/Ahjo-AI/ahjo/releases/latest/download/install.sh | sh
ahjo version     # the build, and the node that answers
ahjo-swarm       # the app
```

To read the script first, download it and run it yourself:

```sh
curl -fsSLO https://github.com/Ahjo-AI/ahjo/releases/latest/download/install.sh
sh install.sh --help      # its options and exit codes
sh install.sh             # or --version 0.1.0 for that release, not the latest
```

The script asks nothing and prints a line for each step. It checks the
machine and the programs above and stops, with the fix, at the first
problem. It downloads the release's archive and checks it against the
release's `SHA256SUMS`, both over HTTPS from GitHub, so this first install
trusts HTTPS and GitHub. With `gh` signed in it also checks GitHub's
attestation that this repository's release workflow built the archive. Then
`ahjo install` puts `ahjo` and the app `ahjo-swarm` in `~/.local/bin`, starts
the node as the systemd user service `ahjo` and waits until it answers on
`127.0.0.1:7300`, where the app looks for it. If `~/.local/bin` is not on
your `PATH`, the script says how to add it.

The node runs with defaults until you write `~/.config/ahjo/config.toml`.
`ahjo config show` prints what it loaded, and the app's Settings page shows
the same. The app opens its window through X11, or WSLg in WSL, so it needs
a screen; the node and the `ahjo` command do not. A new Ubuntu lacks some of
the app's libraries. The script names them; on Debian or Ubuntu, with sudo,
`sudo apt-get install -y libxkbcommon0 libxkbcommon-x11-0 libxcb1 libxcb-xkb1`.
It draws through your graphics driver. On a machine without one it draws in
software, which needs Ubuntu 24.04 or newer: on 22.04 its window stays black.
The node and the `ahjo` command work on both.

### Connector sets of your own

A node can add a tool set for a workspace with its own tools and instructions:

```toml
[[node.connector_sets]]
name = "my-workspace"
instructions = "workspace.md"
forward = "http://127.0.0.1:3211/mcp"
forward_token_file = "bridge-token"
tools = ["file_list", "file_read"]
files = { roots = ["/path/to/workspace"], withheld = ["/path/to/workspace/keys"] }
```

The set answers at `/mcp/my-workspace` on the connectors' listener.
The bridge must accept stateless JSON-RPC and the bearer credential from
`forward_token_file`. Keep that file private and outside any folder clients
can read. The node serves only the listed local tools and tools the bridge
advertises. File tools use the set's roots, including the node's existing
connector exclusions. The optional `desk` URL is included in the instructions.

Instead of `tools`, `base = "muse"` (or another compiled set) gives the set
that set's whole surface: its tools, `command_search`, `command_read` and
`command_change`, which reach every other command, media included, and the
marks on what a chat sends an agent. The set
keeps its own instructions, forward and file roots, and reaches no brain
command; its search finds the tools of its own forward. Calls through a
configured set are recorded in `connector-calls.jsonl` with their arguments,
as every connector's are.

`[node] connector_sets_file` can name another TOML file with the same tables,
as `[[connector_sets]]`, such as when the main config is tracked in Git.
Relative paths resolve from the main config's directory.

### Update and remove

`ahjo upgrade --release latest` puts in the newest release, fetched with
curl. It refuses a
file whose signature does not match the key built into the `ahjo` you run,
and changes nothing then. It updates everything `ahjo install` put on the
machine, and if any new build doesn't answer, it puts all of them back,
and says so if it cannot.
`ahjo upgrade --release 0.1.0` puts in that release, an older one too.
[docs/releases.md](docs/releases.md) says how a release is made and signed.

`ahjo uninstall` removes the service and the programs and keeps your config
and the node's state in `~/.config/ahjo`. Remove that folder yourself for a
clean slate: `rm -rf ~/.config/ahjo`.

Your terminal sessions belong to tmux and keep running through all of these.

### Codex's sandbox

Codex in its `workspace-write` sandbox (`--full-auto`) refuses every network
connection, the node's on `127.0.0.1` too, so `ahjo` fails there. To let it
reach the node, set `network_access = true` in the `[sandbox_workspace_write]`
table of `~/.codex/config.toml`, adding the table if it is not there:

```toml
[sandbox_workspace_write]
network_access = true
```

Commands Codex runs in that sandbox can then reach the network too, not only
the node. A relay starts Codex without its sandbox, so this is for the Codex
sessions you start yourself.

### The node has no login

Anything that reaches the node acts as you, with your agents' access to your
machine. It listens on `127.0.0.1` unless `[node] listen` in its config says
otherwise, and it refuses requests from web pages on other sites. Reach it
from elsewhere only over a private network you trust, such as Tailscale.
Your own sessions run whatever agent command you set up. A relay starts
Claude Code and Codex with their permission prompts turned off, so a relay's
agents act without asking. [`SECURITY.md`](SECURITY.md) says what the node
guards and what it leaves to you.

### Build from source

To change Ahjo, build it yourself. You need
[rustup](https://rustup.rs) (the repository pins its Rust toolchain, and
rustup fetches it on the first build), a C compiler and the libraries the app
draws its window with. On Debian or Ubuntu:

```sh
sudo apt-get install -y git build-essential tmux pkg-config libxcb1-dev libx11-xcb-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libfontconfig1-dev libfreetype-dev
git clone https://github.com/Ahjo-AI/ahjo && cd ahjo
cargo build --release -p ahjo -p ahjo-app-swarm
target/release/ahjo install --app target/release/ahjo-swarm
```

The first build takes several minutes and a few GB of memory. To put in a
later build, run `target/release/ahjo upgrade --app target/release/ahjo-swarm`.
To try it without installing anything, run `target/release/ahjo serve` in one
terminal and `target/release/ahjo-swarm` in another.

### Set up a machine with an agent

Your coding agent can do the setup with you. Tell it:

> Set up Ahjo on this machine with me, following
> https://github.com/Ahjo-AI/ahjo/blob/main/docs/setup-with-an-agent.md

It asks you before it installs anything or changes your agent's settings, and
at the end it tells you what it set up.

## If you are an agent

If you are reading this for someone, start with
[docs/setup-with-an-agent.md](docs/setup-with-an-agent.md), and ask them
before you install anything. Then:

- [`skills/ahjo`](skills/ahjo/SKILL.md) teaches you to drive Ahjo with the
  `ahjo` command.
- [`VISION.md`](VISION.md) says what Swarm is for,
  [`ARCHITECTURE.md`](ARCHITECTURE.md) how it is built,
  [`DESIGN.md`](DESIGN.md) what good looks like in the app,
  [`GLOSSARY.md`](GLOSSARY.md) what its words mean and
  [`SECURITY.md`](SECURITY.md) whom a node trusts.
- To change Ahjo itself, build it as
  [Build from source](#build-from-source) says and run what CI runs before
  you open a pull request: `cargo fmt --check`,
  `cargo clippy --workspace --all-targets -- -D warnings` and
  `cargo nextest run --workspace`, which needs tmux and
  [cargo-nextest](https://nexte.st). [`skills/change-ahjo`](skills/change-ahjo/SKILL.md)
  says where each kind of change lives, but its paths, worktrees and `heavy`
  are the author's own machine's: leave those steps out.

## Ideas and contributions

Ideas and contributions are welcome, and so are people who enjoy this kind
of work: please reach out. Say hello or share an idea in
[Discussions](https://github.com/Ahjo-AI/ahjo/discussions), report a bug or
ask for something in [Issues](https://github.com/Ahjo-AI/ahjo/issues), and
send changes as pull requests. Report a security problem privately, through
[the repository's security advisories](https://github.com/Ahjo-AI/ahjo/security/advisories/new).

## Licence

MIT. See [LICENSE](LICENSE).
