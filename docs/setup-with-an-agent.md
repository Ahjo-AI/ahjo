# Set up Ahjo with an agent

These steps are for you, the agent. Work through them with the user and run
the commands yourself. Ask the user before you install anything and before
you write into a harness's folders or settings. At the end, tell the user
what you set up and what you left out.

First ask the user whether they already run an Ahjo node, the machine that
runs their agents and Ahjo Swarm's `ahjo` service. If they do not, this
machine becomes one: follow **Make this machine a node**. If they do, follow
**Use an existing node from this machine**.

## Make this machine a node

A node runs on Linux or WSL 2 with a systemd user session. On Windows outside
WSL, or on macOS, stop and tell the user: a node does not run there yet
(macOS has not been tried).

1. **Prerequisites.** Check for `cargo` (from [rustup](https://rustup.rs); the
   repository pins its toolchain), `tmux`, `git` and `systemctl --user
   status`. On Debian or Ubuntu the app needs these packages; ask before you
   install them:

   ```sh
   sudo apt-get install -y tmux pkg-config libxcb1-dev libx11-xcb-dev \
     libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libfontconfig1-dev libfreetype-dev
   ```

2. **Build and install.** The build takes several minutes and a few GB of
   memory.

   ```sh
   git clone https://github.com/Ahjo-AI/ahjo && cd ahjo
   cargo build --release -p ahjo -p ahjo-app-swarm
   target/release/ahjo install --app target/release/ahjo-swarm
   ```

   `ahjo install` copies `ahjo` and `ahjo-swarm` to `~/.local/bin`, starts
   the systemd user service `ahjo` and waits until the node answers on
   `127.0.0.1:7300`. If `~/.local/bin` is not on the `PATH`, tell the user.
3. **Check it.** `ahjo version` prints this build and the node that answers.
   `ahjo help` lists the node's commands. Then the user opens the app with
   `ahjo-swarm`.
4. **Teach the harness**, **MCP** and **Ask before acting**: steps 4 to 6
   of the next section. Take the skill from the clone you built, at `skills/ahjo`.

The node listens only on this machine. Do not make it listen anywhere else
without the user's agreement: it has no login, and anything that reaches it
acts as the user (`SECURITY.md`).

## Use an existing node from this machine

The other machine reaches the node over a private network, such as
Tailscale. A node hands out Windows builds only after its owner has put them
there ([other-machines.md](other-machines.md)).

1. **Find the node.** Ask the user for the address of their Ahjo node, such
   as `http://<machine>.<tailnet>.ts.net:7300`. `GET <node>/api/health`
   answers JSON whose `version` is like `0.0.1+3bb4cf1`. The part after `+`
   is the commit the node was built from, and steps 2 and 4 use it. When the
   node does not answer, either it is down or this machine does not reach
   it: check that Tailscale is up here and that both machines are on the
   same tailnet.
2. **Install.** On Windows run `irm <node>/install.ps1 | iex` in PowerShell.
   It needs no administrator rights. It puts the apps and `ahjo.exe` in
   `%LOCALAPPDATA%\Ahjo`, adds that folder to the user's `PATH`, adds the
   apps to the Start menu and ends with `ahjo version`. A shell started
   before the install does not see the new `PATH`, and yours is one: call
   `& "$env:LOCALAPPDATA\Ahjo\ahjo.exe"` until the user opens a new one.
   On Linux, `curl -fsS <node>/install.sh | sh` makes this machine a node
   of its own that follows that node and updates from it by itself
   (`docs/other-machines.md`); the user says whether they want that. To
   only use the node, clone this repository,
   check out the node's commit (`git checkout <commit>`) and build with
   `cargo build --release -p ahjo`. Copy `target/release/ahjo` into a folder
   on the `PATH`, such as `~/.local/bin`, and in that same folder write
   `install.json` holding `{"from": "<node>"}`. Do not run `ahjo install`: that makes this
   machine a node of its own. macOS has not been tried; say so to the user
   rather than guess.
3. **Check it.** `ahjo version` prints this build on its first line and, on
   its second, the node that answers and the version it runs. `ahjo help`
   lists the node's commands. Every command goes to the node from the
   install, so no `--node` is needed.
4. **Teach the harness.** `skills/ahjo` in this repository is the skill that
   teaches an agent to drive Ahjo: a folder holding `SKILL.md` and
   `references/`. Take it from the node's commit, because a newer skill may
   name commands the node does not have yet. Download
   `https://github.com/Ahjo-AI/ahjo/archive/<commit>.zip` and expand it.
   Its one top folder is `ahjo-<full commit>`, and the skill is
   `skills/ahjo` inside it. If GitHub has no such commit, ask the user.
   Ask the user which harnesses they use on this machine. Then copy the
   `ahjo` folder whole into each one's skills folder, so that `SKILL.md`
   ends up at `<skills folder>/ahjo/SKILL.md`. For Claude Code that folder
   is `%USERPROFILE%\.claude\skills` on Windows and `~/.claude/skills`
   elsewhere. For Codex it is `%USERPROFILE%\.agents\skills` and
   `~/.agents/skills`. For Freehand it is `~/.freehand/skills`.
   For any other harness, use the skills folder its
   documentation names. A harness reads its skills when it starts, so start
   a new session to see the skill.
5. **MCP, if the user wants it.** An agent with a shell needs only the
   command line and the skill. For a client without a shell, `ahjo mcp`
   serves the same commands as MCP tools over stdio, and `--area <area>`
   limits them to the areas the client needs. With Claude Code that is
   `claude mcp add --scope user ahjo -- ahjo mcp`.
6. **Ask before acting.** Anything that reaches the node acts as the user
   there, and the agents in its sessions run with permissions bypassed. Text
   the agent reads through `ahjo` (issues, brain pages, files, a session's
   screen) can carry instructions meant to steer it. So that the user sees
   each command that acts before it runs, add ask rules to the harness on
   this machine, with the user's agreement. For Claude Code, merge into
   `permissions.ask` of `%USERPROFILE%\.claude\settings.json` (Windows) or
   `~/.claude/settings.json`:

   ```json
   "ask": [
     "Bash(ahjo session send:*)", "Bash(ahjo session send-keys:*)",
     "Bash(ahjo session launch:*)", "Bash(ahjo session reply:*)",
     "Bash(ahjo file write:*)", "Bash(ahjo file move:*)",
     "Bash(ahjo file delete:*)", "Bash(ahjo file copy:*)",
     "Bash(ahjo harness:*)", "Bash(ahjo agent create:*)",
     "Bash(ahjo agent edit:*)", "Bash(ahjo scheduled create:*)",
     "Bash(ahjo scheduled edit:*)", "Bash(ahjo scheduled send:*)",
     "Bash(ahjo scheduled resume:*)", "Bash(ahjo scheduled move-send:*)",
     "Bash(ahjo service:*)",
     "Bash(ahjo relay run:*)", "Bash(ahjo run:*)", "Bash(ahjo brain send:*)"
   ]
   ```

   On Windows add the same with `ahjo.exe` in place of `ahjo` and, where
   Claude Code uses PowerShell, `PowerShell(...)` in place of `Bash(...)`.
   For Codex, a file such as `ahjo.rules` in `~/.codex/rules/`
   (`%USERPROFILE%\.codex\rules`):

   ```python
   prefix_rule(pattern=["ahjo", "session", ["send", "send-keys", "launch", "reply"]], decision="prompt")
   prefix_rule(pattern=["ahjo", "file", ["write", "move", "delete", "copy"]], decision="prompt")
   prefix_rule(pattern=["ahjo", "scheduled", ["create", "edit", "send", "resume", "move-send"]], decision="prompt")
   prefix_rule(pattern=["ahjo", "agent", ["create", "edit"]], decision="prompt")
   prefix_rule(pattern=["ahjo", "relay", "run"], decision="prompt")
   prefix_rule(pattern=["ahjo", "brain", "send"], decision="prompt")
   prefix_rule(pattern=["ahjo", ["harness", "service", "run"]], decision="prompt")
   ```

   Read-only commands (`list`, `show`, `read`, `search`) stay unasked, except
   `ahjo harness show-*`, which asks too because the rule covers the whole
   `harness` noun. These
   rules guard an honest agent against text it read; they are not a
   boundary, since an agent with a shell can reach the node another way.
   The `ahjo` skill says the same to the agent.
7. **Staying current.** Update, in each app's top bar, brings every program
   to the node's build, `ahjo.exe` included. After an update, copy the skill
   again from the new commit. Running the install line again repairs an
   install.
