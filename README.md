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
you questions and pictures, and you answer. You can install Swarm today, from
source. Brain and Desk are not ready yet.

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
  state. Swarm tells you when Claude Code needs you and when Claude Code or
  Codex finishes. Any other program that runs in a terminal works in a
  session too.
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
  judge (an agent) or both decide whether the work passes. Start a run and
  come back to the result.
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
it links to and the pages that link to it. You can also search, edit and
replay how the notes grew.

**Not yet available to install.** The app is in this repository, but search
and editing need a server that isn't published yet.

![Ahjo Brain: a map of 79 pages as stars grouped by subject](docs/images/brain-map.png)
<sub>Ahjo Brain's map of a made-up set of 79 pages.</sub>

## <img src="bin/ahjo-desk/assets/icon/ahjo-desk-256.png" width="32" alt=""> Ahjo Desk

Agents bring you what needs your eye here, such as a question with options, a
picture, a video or a rendered page. You compare the options side by side,
mark what you see and answer in your own words. The answer goes back to the
agent that asked.

**Not yet available to install.** The app is in this repository, but the
server it talks to isn't published yet.

![Ahjo Desk: an agent's question with two options side by side](docs/images/desk-compare.png)
<sub>An agent's question in Ahjo Desk, with its two options side by side.</sub>

## Getting started

Ahjo is early software, used every day by its author. There are no
ready-built downloads yet, so you build Swarm from source on Linux or WSL. A
one-line install, for you or your agent to run, is planned.

### Requirements

- Linux, or WSL 2 on Windows, with a systemd user session. If
  `systemctl --user status` answers, you have one. On Windows, run both the
  node and the app inside WSL 2.
- [rustup](https://rustup.rs). The repository pins its Rust toolchain, and
  rustup fetches it on the first build.
- git, a C compiler, tmux and the libraries the app draws its window with.
  On Debian or Ubuntu:

  ```sh
  sudo apt-get install -y git build-essential tmux pkg-config libxcb1-dev libx11-xcb-dev \
    libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libfontconfig1-dev libfreetype-dev
  ```

Other machines, Windows ones included, can use a node over a private
network. [docs/other-machines.md](docs/other-machines.md) says how. Nobody
has tried macOS yet.

### Install

```sh
git clone https://github.com/Ahjo-AI/ahjo && cd ahjo
cargo build --release -p ahjo -p ahjo-app-swarm
target/release/ahjo install --app target/release/ahjo-swarm
~/.local/bin/ahjo version     # the build, and the node that answers
~/.local/bin/ahjo-swarm       # the app
```

The first build takes several minutes and a few GB of memory.

`ahjo install` copies both programs to `~/.local/bin`, starts the node as the
systemd user service `ahjo` and waits until it answers on `127.0.0.1:7300`,
where the app looks for it. The node runs with defaults until you write
`~/.config/ahjo/config.toml`. `ahjo config show` prints what it loaded, and
the app's Settings page shows the same.

To try it without installing anything, run the node in one terminal and the
app in another:

```sh
target/release/ahjo serve
target/release/ahjo-swarm
```

To put in a later build, run `target/release/ahjo upgrade --app
target/release/ahjo-swarm`. It updates everything `ahjo install` put on the
machine, and if any new build doesn't answer, it puts all of them back. `ahjo uninstall` removes the service and the programs and keeps
your config. Your terminal sessions belong to tmux and keep running through
all three.

**The node has no login.** Anything that reaches it acts as you, with your
agents' access to your machine. It listens on `127.0.0.1` unless
`[node] listen` in its config says otherwise, and it refuses requests from
web pages on other sites. Reach it from elsewhere only over a private network
you trust, such as Tailscale. Your own sessions run whatever agent command
you set up. A relay starts Claude Code and Codex with their permission
prompts turned off, so a relay's agents act without asking.
[`SECURITY.md`](SECURITY.md) says what the node guards and what it leaves to
you.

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
- [`skills/change-ahjo`](skills/change-ahjo/SKILL.md) is how to change Ahjo
  itself.

## Licence

MIT. See [LICENSE](LICENSE).
