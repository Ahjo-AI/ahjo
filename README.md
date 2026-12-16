# Ahjo

Ahjo is a workspace for working with coding agents such as Claude Code and
Codex. They run in terminals, and once several of them are working at once it
gets hard to see which one needs you, what each has changed and what work is
still open. Ahjo puts all of that in one native app, and gives your agents a
command line that can do everything the app can, so they can drive it too.
It runs the agent programs you already have, signed in as you.

Ahjo is three apps that share one look: **Ahjo Swarm**, where you run your agents;
**Ahjo Brain**, for exploring what you know; and **Ahjo Desk**, where agents
bring you questions and pictures and you answer. Swarm is the one you can
install today, from source.

![Ahjo Swarm: three agents working side by side in one window](docs/images/swarm-sessions-night.png)

<sub>The screenshots show made-up data: a small workshop that makes tide
clocks. The agents in them are scripted stand-ins for Claude Code and
Codex.</sub>

## Ahjo Swarm

Swarm is two programs: `ahjo`, a node that runs on the machine where your
agents work, and `ahjo-swarm`, the app. The node keeps your agents in tmux,
so they keep running when you close the app, restart the node or upgrade it.

- **Sessions.** Start an agent in a folder in a few keystrokes and split the
  window to watch several at once. Each session shows its agent and its
  state. Swarm tells you when Claude Code needs you and when Claude Code or
  Codex finishes; any other program that runs in a terminal works in a
  session too.
- **Files.** Browse, read and edit what your agents wrote, with their
  uncommitted changes marked in the margin, pictures and 3D models in a
  viewer, and an outline of the file.
- **Issues.** The open work across your projects, from
  [Beads](https://github.com/gastownhall/beads) stores and GitHub
  repositories.
- **Harness and saved agents.** See and edit what shapes an agent started in
  a folder: the instructions, skills, hooks and settings its program (its
  harness, such as Claude Code) loads there. Save a setup that works as a
  saved agent and start it again by name.
- **Relays.** Chain agents into a graph of steps, with gates where code, a
  judging agent or you decide whether a step's work passes. Start a run and
  come back to the result.
- **Operations and Host.** Send prompts to sessions on a schedule, and watch
  the machine itself: its services, disks and health.
- **Report.** Put a pin on anything in the window, write a line, and it is
  filed as an issue in the project you choose, with the picture attached.

![Files: an agent's uncommitted change marked in the margin](docs/images/swarm-files-code.png)
<sub>**Files:** an agent's uncommitted change, marked in the margin.</sub>

![Issues: open work across two projects, with a two-month activity strip](docs/images/swarm-issues.png)
<sub>**Issues:** open work across two projects, with two months of activity.</sub>

![Relays: plan, build, a check that must pass, and a gate you decide](docs/images/swarm-relays.png)
<sub>**Relays:** plan, build, a check that must pass, then a gate you decide.</sub>

![Report: a pin on the printed dial and the words about it](docs/images/swarm-report-mode.png)
<sub>**Report:** a pin on a picture and the line that goes with it.</sub>

### The command line

Everything the app does, an agent can do with `ahjo <noun> <verb>`, for
example `ahjo session list`, `ahjo file read <path>` or `ahjo issue show
<id>`. `ahjo help` lists the node's commands, `ahjo <noun>` lists a noun's
verbs and `--json` answers in JSON. The same commands are MCP tools:
`ahjo mcp` serves them over stdio, and the node serves them over HTTP at
`/mcp/<area>`, one per area (`ahjo help` lists them). [`skills/ahjo`](skills/ahjo/SKILL.md) is a skill that teaches
an agent to use them.

## Ahjo Brain

A map and reader for a knowledge base kept as Markdown pages: every page a
star grouped by subject, a reader with the links into and out of each page,
search, editing and a replay of how the knowledge grew.

**Not yet available to install.** The app is in this repository, but its
search and editing need a server that is not published yet.

![Ahjo Brain: a page in the reader with its links](docs/images/brain-reader.png)
<sub>**Ahjo Brain:** a page in the reader, with the pages it links to and from.</sub>

## Ahjo Desk

Where your agents bring you what needs your eye: a question with options, a
picture, a video or a rendered page. You compare options side by side, mark
what you see and answer in your own words; the answer goes back to the agent
that asked.

**Not yet available to install.** The app is in this repository, but the
server it talks to is not published yet.

![Ahjo Desk: an agent's question with two options side by side](docs/images/desk-compare.png)
<sub>**Ahjo Desk:** an agent's question, its two options side by side.</sub>

## Getting started

Ahjo is early software, used every day by its author. There are
no ready-built downloads yet: you build Swarm from source on Linux or WSL. A
single install command, for you or your agent to run, is planned.

### Requirements

- Linux, or WSL 2 on Windows, with a systemd user session
  (`systemctl --user status` answers). On Windows, run both the node and the
  app inside WSL 2.
- [rustup](https://rustup.rs). The repository pins its Rust toolchain, and
  rustup fetches it on the first build.
- git, a C compiler and tmux.
- The window system's libraries for the app. On Debian or Ubuntu:

  ```sh
  sudo apt-get install -y git build-essential tmux pkg-config libxcb1-dev libx11-xcb-dev \
    libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libfontconfig1-dev libfreetype-dev
  ```

Other machines, Windows ones included, can use a node over a private
network (see
[Use Ahjo from other machines](docs/other-machines.md)). macOS has not been
tried.

### Install

```sh
git clone https://github.com/Perttulands/ahjo && cd ahjo
cargo build --release -p ahjo -p ahjo-app-swarm
target/release/ahjo install --app target/release/ahjo-swarm
~/.local/bin/ahjo version     # the build, and the node that answers
~/.local/bin/ahjo-swarm       # the app
```

The first build takes several minutes and a few GB of memory.

`ahjo install` copies both programs to `~/.local/bin`, starts the node as the
systemd user service `ahjo` and waits until it answers on `127.0.0.1:7300`,
where the app looks for it. The node runs with defaults until you write
`~/.config/ahjo/config.toml`; `ahjo config show` prints what it loaded, and
the app's Settings page shows the same.

To try it without installing anything, run the node in one terminal and the
app in another:

```sh
target/release/ahjo serve
target/release/ahjo-swarm
```

A later build goes in with `target/release/ahjo upgrade --app
target/release/ahjo-swarm`, which puts the previous build back if the new one
does not answer. `ahjo uninstall` removes the service and the programs and
keeps your config. Your terminal sessions belong to tmux and live on through
all three.

**The node has no login.** Anything that reaches it acts as you, with your
agents' access to your machine. It listens on `127.0.0.1` unless
`[node] listen` in its config says otherwise, and it refuses requests from
web pages of other sites. Reach it from elsewhere only over a private network
you trust, such as Tailscale. Your sessions run the agent command you
configure, but a relay starts Claude Code and Codex with their permission
prompts turned off, so its agents act without asking.
[`SECURITY.md`](SECURITY.md) says what the node guards and what it leaves to
you.

### Set up a machine with an agent

Your coding agent can do the setup with you. Tell it:

> Set up Ahjo on this machine with me, following
> https://github.com/Perttulands/ahjo/blob/main/docs/setup-with-an-agent.md

It works through the steps in
[docs/setup-with-an-agent.md](docs/setup-with-an-agent.md), asks you before
it installs anything or changes your agent's settings, and tells you at the
end what it set up.

## How it is built

Ahjo is written in Rust. [`VISION.md`](VISION.md) says what Swarm is for,
[`ARCHITECTURE.md`](ARCHITECTURE.md) how it is built and
[`DESIGN.md`](DESIGN.md) what good looks like in the app.
[`skills/change-ahjo`](skills/change-ahjo/SKILL.md) is how agents change Ahjo
itself.

## Licence

MIT. See [LICENSE](LICENSE).
