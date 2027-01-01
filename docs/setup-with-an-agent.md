# Set up Ahjo with an agent

These steps are for you, the agent. Work through them with the user and run
the commands yourself. Ask the user before you install anything and before
you write into a harness's folders or settings. At the end, tell the user
what you set up and what you left out.

If you are Codex in its `workspace-write` sandbox (`--full-auto`), the
sandbox refuses every network connection, so the download and every `ahjo`
command fail. Tell the user, and do step 1 of **Make this machine a node**
first.

Then find out whether the user already runs an Ahjo node, the machine that
runs their agents and Ahjo Swarm's `ahjo` service. `ahjo version` answers
with a node when this machine is one or uses one; otherwise ask. If there is
none, this machine becomes one: follow **Make this machine a node**. If there
is, follow **Use an existing node from this machine**. If the user wants
only Ahjo Desk, where agents bring them questions, follow **Set up Ahjo Desk
alone**: it needs no node. If they want only Ahjo Brain, which keeps notes
that they and their agents search and write, follow **Set up Ahjo Brain
alone**: it needs none either.

## Make this machine a node

A node runs on Linux on x86_64 or in WSL 2, with systemd user services. On
Windows outside WSL, or on macOS, stop and tell the user: a node does not run
there yet (macOS has not been tried).

1. **Codex's sandbox.** If the user runs Codex in its `workspace-write`
   sandbox, `ahjo` fails there, because the sandbox refuses the connection
   to the node. With the user's agreement, set `network_access = true` in
   the `[sandbox_workspace_write]` table of `~/.codex/config.toml`, adding
   the table if it is not there:

   ```toml
   [sandbox_workspace_write]
   network_access = true
   ```

   Tell them that commands Codex runs in that sandbox can then reach the
   network too, not only the node. Codex reads it when a session starts, so
   if you are that Codex, ask the user to start you again before you go on.
2. **Install.** Tell the user what the install does, then run it as the
   user, without sudo:

   ```sh
   curl -fsSLO https://github.com/Ahjo-AI/ahjo/releases/latest/download/install.sh
   sh install.sh
   ```

   If `curl` fails with 404, check `https://github.com/Ahjo-AI/ahjo/releases`.
   When it lists no release, there is none yet: build from source as the
   README's Build from source says, and tell the user why.

   The script asks nothing, prints one line per step and stops at the first
   problem with its fix on a `fix:` line. Follow that line: it names the
   cause, which the exit code only sorts (`sh install.sh --help` lists
   them). The script checks the download against the release's checksums,
   installs `ahjo` and the app `ahjo-swarm` in `~/.local/bin`, starts the
   systemd user service `ahjo` and waits until the node answers on
   `127.0.0.1:7300`. Where it stops:

   - **4**, a program is missing: tmux, git, Beads (`bd`), curl or wget,
     tar or sha256sum. Ask the user before you install what it names.
   - **5**, the user's systemd cannot run the node. In WSL with systemd off,
     the fix needs root and a restart of WSL, so give the user the steps it
     prints. A shell reached through `su` or `sudo` must be a direct login
     as the user instead. Outside WSL it may ask for lingering, so the node
     keeps running after the user logs out.
   - **6**, the download failed: the network, or no such release.
   - **7**, the download did not check out. Stop and tell the user; do not
     work around it.
   - **3**, this machine cannot run Ahjo (not Linux, not x86_64, or root).

   Fix one thing, then run `sh install.sh` again: it stops at the first
   problem only. If `~/.local/bin` is not on the `PATH`, the script says how
   to add it; tell the user, and call `~/.local/bin/ahjo` until a new shell
   has it.
3. **Check it.** `ahjo version` prints this build and the node that answers.
   `ahjo help` lists the node's commands. Then the user opens the app with
   `ahjo-swarm`. If the script warned that the app lacks libraries, ask
   before you install them with the `apt-get` line it gave.
   In WSL the script ends with how to keep Linux running when the last
   terminal closes; without that the node and its sessions stop then. It
   changes a Windows file and restarts WSL, which would end you too if you
   run there, so give the user the steps.
4. **Teach the harness**, **MCP** and **Ask before acting**: steps 4 to 6
   of the next section. The commit after the `+` in `ahjo version`'s
   first line names the skill to take.
5. **Staying current.** `ahjo upgrade --release latest` puts in the newest
   release and refuses one whose signature does not match. If the new build
   does not answer, it puts the old one back, and says so if it cannot.
   Copy the skill again afterwards.

The node listens only on this machine. Do not make it listen anywhere else
without the user's agreement: it has no login, and anything that reaches it
acts as the user (`SECURITY.md`).

## Set up Ahjo Desk alone

This works from the first release after 0.1.0. The machine is as for a node,
Linux on x86_64 or WSL 2 with systemd user services, but tmux, git and Beads
are not needed.

1. **Codex's sandbox.** As in step 1 above: `desk` reaches its server on
   this machine the same way.
2. **Install.** Tell the user what the install does, then run it as the
   user, without sudo:

   ```sh
   curl -fsSLO https://github.com/Ahjo-AI/ahjo/releases/latest/download/install.sh
   sh install.sh desk
   ```

   It stops and names fixes as step 2 above says. It installs `desk`, the
   app `ahjo-desk` and `ahjo` in `~/.local/bin`, starts the desk's server as
   the systemd user service `ahjo-desk-main` and gives the app its address,
   unless the app already opens other desks.

   If the user has a desk on another machine and wants it here, run `desk
   backup FOLDER` there, copy the folder to this machine and run `sh
   install.sh desk --backup FOLDER` instead. The new desk server has the old
   one's name, questions, answers and settings, but only this machine reaches
   it, and it has no connection to a brain. The two do not follow each other,
   so tell the user to answer only on the new one, and to run `ahjo uninstall
   desk` on the old one when the new one works (`ahjo uninstall desk NAME` if
   it is not called main).
3. **Check it.** `ahjo installed` lists the desk with its address and
   health. Then the user opens the app with `ahjo-desk`. `desk --help` says
   how an agent asks a question and reads the answer.
4. **Staying current.** `ahjo upgrade --release latest` updates the server,
   the command, the app and `ahjo` together, or puts them all back.
   `ahjo uninstall desk` removes them and keeps the questions and answers.

## Set up Ahjo Brain alone

This works from the first release after 0.1.0. The machine is as for a node,
Linux on x86_64 or WSL 2 with systemd user services. Git is needed; tmux and
Beads are not.

1. **Codex's sandbox.** As in step 1 of **Make this machine a node**: `brain`
   reaches its server on this machine the same way.
2. **Install.** Tell the user what the install does, then run it as the
   user, without sudo:

   ```sh
   curl -fsSLO https://github.com/Ahjo-AI/ahjo/releases/latest/download/install.sh
   sh install.sh brain
   ```

   It stops and names fixes as step 2 of **Make this machine a node** says.
   It installs `brain`, the app `ahjo-brain` and `ahjo` in `~/.local/bin`,
   puts what it searches by meaning with in `~/.local/share/ahjo/brain-model`
   and starts the brain's server as the systemd user service
   `ahjo-brain-main`. Every change to a page is a Git commit. If it warns
   that Git has no name and address set, pages are saved all the same, and
   what is missing is filled in by what the machine calls the user, such as
   their account's name; ask whether they want to set them.
3. **The pages.** Ask the user whether they have notes to use. If not, there
   is nothing to do: the new brain is an empty Git repository, and `brain
   where --pages` says where. If they have, the notes must be Markdown files
   in a Git repository. Name their folder in
   `~/.config/ahjo/brain/main.toml`, leaving its `[server]` section as it is,
   and run `systemctl --user restart ahjo-brain-main`:

   ```toml
   [brain]
   pages = "~/notes"
   ```

   Then `brain check` lists what it cannot read or follow in them. It changes
   nothing.
4. **Check it.** `ahjo installed` lists the brain with its address and
   health. Then the user opens the app with `ahjo-brain`. `brain --help` says
   how an agent searches, reads and writes, and **Give an agent the brain's
   tools** below gives it to an agent as MCP tools.
5. **Staying current.** `ahjo upgrade --release latest` updates the server,
   the command, the app, the model and `ahjo` together, or puts them all
   back. `ahjo uninstall brain` removes them and keeps the pages. Where
   Swarm is installed, its `ahjo` does this, and must be as new as Brain:
   the install says when it is older and how to upgrade it.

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
   only use the node, build `ahjo` from source with the tools the README's
   Build from source names:
   `git clone https://github.com/Ahjo-AI/ahjo && cd ahjo`, check out the
   node's commit (`git checkout <commit>`) and build with
   `cargo build --release -p ahjo`. Copy `target/release/ahjo` into a folder
   on the `PATH`, such as `~/.local/bin`, and in that same folder write
   `install.json` holding `{"from": "<node>"}`. Do not run `ahjo install`: that makes this
   machine a node of its own. macOS has not been tried; say so to the user
   rather than guess.
3. **Check it.** `ahjo version` prints this build on its first line and, on
   its second, the node that answers and the version it runs. `ahjo help`
   lists the node's commands. Every command goes to the node from the
   install, so no `--node` is needed. Inside Codex's sandbox, `ahjo` fails
   until step 1 of **Make this machine a node** allows it.
4. **Teach the harness.** `skills/ahjo-swarm` in this repository is the skill that
   teaches an agent to drive Ahjo: a folder holding `SKILL.md` and
   `references/`. Take it from the node's commit, because a newer skill may
   name commands the node does not have yet. Download
   `https://github.com/Ahjo-AI/ahjo/archive/<commit>.zip` and expand it.
   Its one top folder is `ahjo-<full commit>`, and the skill is
   `skills/ahjo-swarm` inside it. If GitHub has no such commit, ask the user.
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
   The `ahjo-swarm` skill says the same to the agent.
7. **Staying current.** Update, in each app's top bar, brings every program
   to the node's build, `ahjo.exe` included. After an update, copy the skill
   again from the new commit. Running the install line again repairs an
   install.

## Give an agent the brain's tools

On a machine that has Ahjo Brain's `brain` command, `brain mcp` gives an agent tools to search, read and write the brain.
It works at the brain's home and on any other machine that reaches it. Run the
line for your agent once:

```sh
claude mcp add --scope user brain -- brain mcp
codex mcp add brain -- brain mcp
```

Then start a new session and ask the agent to search the brain. Where
`brain map` works, `brain mcp` does. An agent started with `BRAIN_READ_ONLY=1`
gets no tools this way, because some of them write; it reads with the `brain`
command.

## Let ChatGPT use the brain

A chat that does not run on your machines can use the brain once you open a
door for chats and give the chat a token. `SECURITY.md` says what that lets it
do; read it first.

1. On the brain's home, add a line under `[server]` in the brain's file, and
   start the brain's server again:

   ```toml
   connectors = "127.0.0.1:7331"
   ```

2. Make the chat's token. Name what it may do: `read`, `ask` (your own coding
   agent answers it, on your quota), `write` (read it and change it), or
   several:

   ```sh
   brain connector add chatgpt --may read
   ```

3. ChatGPT cannot send a token itself, so OpenAI's `tunnel-client` sends it.
   Write `Bearer`, a space and the token into a file that only you can read,
   and start the tunnel you made at OpenAI with:

   ```sh
   MCP_EXTRA_HEADERS="Authorization: file:/path/to/that/file" \
     tunnel-client run --mcp.server-url http://127.0.0.1:7331/mcp ...
   ```

   Lead no tunnel to the brain's own address: it asks for no token.

`brain connector list` says what each chat may do and when it last called.
`brain connector revoke chatgpt` ends one at once.
