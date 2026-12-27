# Security

This file is Ahjo's trust model: whom a node acts for, where its guards
stand, and what it does not defend against. A review holds the code to it.

## Whom a node acts for

**A node acts for one user, and everything that reaches it acts as that
user.** The one exception is a Brain server's door for chats, below, where
each chat has a token and may do only what the user said when they made it.
Swarm adds no logins, no per-user checks and no permission checks of its own
(`VISION.md`, No permissions inside Swarm). An agent has the access
it already has on the machine. A remote tool set runs every command as the
user.

That principle is about who the caller is, not about what a call may do. A
handler may still hold an agent's call to more than the user's own, by the
way the call came in: Files asks its `[files] guards` before an MCP call
writes a path, and not before the app's (`kit/node-kit/src/mcp/mod.rs`,
`transport`). Keep such checks.

The guards are of three kinds, and this file says which is which: what the
node enforces, what the deployment provides, and what a client provides.

## Who can reach a node

The node enforces:

- **The request guard** (`kit/node-kit/src/serve/trust.rs`), on every HTTP
  route and socket upgrade. `Host` must name this node (an IP literal,
  `localhost` or one of its own names), which defeats DNS rebinding. When
  `Origin` is present, its scheme, host and port must be this node's own, so
  a page from another site cannot drive the node from a browser. A request
  without `Origin` passes after the `Host` check: this guard is against
  browser requests, not against other programs. Tests:
  `kit/node-kit/tests/areas.rs`, `foreign_origins_and_rebinding_hosts_are_refused`.
- **The Funnel rule.** A request carrying Tailscale Funnel's header, which
  Funnel adds to what it brings from the public internet, is refused on
  every route.
- **The connectors' door serves only the tool sets.** `[node] connectors` is a
  second listener whose router has the tool sets and nothing else
  (`kit/node-kit/src/mcp/http.rs`).
- **A Desk or Brain server is closed to other machines until its file opens
  it.** It answers only to loopback's names and those its `hosts` lists, so
  without `hosts` a forward that passes on the name it was reached by is
  refused too. One that hides itself looks like a program on this machine
  (`Trust::only` in `kit/node-kit/src/serve/trust.rs`).

The deployment provides:

- **Loopback.** Each listener binds the address its config names. Keeping
  both on loopback is the configuration's job, not the node's.
- **Tunnels.** A remote connector's tunnel is routed to the connectors' door,
  never to the node's own port. A Cloudflare tunnel is not Funnel: whom it
  lets through is Cloudflare Access's decision.

## A Brain server's door for chats

A Brain server can let a chat outside this machine, such as ChatGPT, use the
brain without Ahjo Swarm. This door is closed until the user opens it with
`[server] connectors` in the brain's file. It is a second address that chats
use to call the brain's tools (over MCP, the Model Context Protocol), and it
answers nothing else. The server's own address asks for no token and is for
the programs of this machine, so the route from the internet (a tunnel) must
never lead to it.

- **Every chat has its own token.** The user makes it with `brain connector
  add`, sees it once, and says what it may do: read, ask, write, or several of
  these. It ends after a year unless the user says otherwise. A call with no
  token, a wrong one, an ended one or a revoked one gets the same refusal.
- **Read is the whole brain, pages about the user included.** What a chat
  reads may leave the machine through it.
- **Ask has the user's own coding agent answer from the pages.** It spends the
  user's quota with that agent.
- **Write changes any page.** A chat that was misled by something it read can
  spoil pages. Each write is one Git commit under the chat's name, so it can
  be seen and undone. No chat is offered a way to delete or move a page.
- **An original goes for good only by the user's own command** (AH257).
  `brain take-out` runs on the brain's machine, asks in a terminal for the
  original's name, and deletes the files itself. The server has no request that
  starts it, so no chat, app, timer or tool set can. The terminal is a guard
  against accidents, not against an agent on this machine, which can do what
  the user can. The backup's copy goes by the program that the brain's file
  names (`[brain.backup] take_out`), and `brain status` names one that is
  unfinished. The command says each time what it cannot reach: the page in
  Git's history, words of it on other pages, and what a model has read.
- **Revoking works at once.** A call that had begun is finished; none begins
  after.
- **Each call is recorded without its content**: which chat, which tool, when,
  how it ended, and the page and commit of a write. A write that cannot be
  recorded is refused.

Whoever holds a token is that chat to the server. It does not notice a token
used from another place; `brain connector list` says when each was last used.

Chats that reach the brain through Ahjo Swarm's connectors' door use Swarm's
rules and no tokens, as before. Swarm tells the server which chat a call is
for, and a write has that name in its commit. The server's own address asks
for no token, so any program that reaches it can give such a name; the name
says who wrote and allows nothing. A change that an agent on this machine makes
is saved with its session's name, the program it runs in and its model. Any
program here can give a name: it proves nothing and allows nothing. It is sent
to the brain's copy on GitHub with the saved change.

## What a remote client can run

- **A connector reaches what an agent here reaches.** A chat is a copilot
  the user steers, trusted to configure and build as an agent on this
  machine is (AH135, 2026-12-15): its set names the tools it uses most, and
  `command_change` runs any other change. The tool is marked as one that may
  destroy, but on 2026-12-15 neither ChatGPT nor Grok asked the user before
  calling it (ahjo-kxfr), so a client's confirmation cannot be counted on.
  A chat that reads an injected page could make any change; the mark below
  and the record are what show it afterwards. A set can still limit
  `command_change` to a list (`ToolSet::changes`); no connector's does. No
  set reaches the `brain_*` commands: the sets that forward the brain
  server's MCP tools list those instead, and `command_read` and
  `command_change` run those too, by that server's own word on what only
  reads. What they may do is decided by the server that serves the brain.
- **A chat reads the whole Desk and can record the user's answer.** Through
  the connectors a chat reads every ask, with its rounds, marks and captions,
  may comment under its own name, and may submit an answer the user gave in
  that chat. The node cannot check that the user said it: a misled chat could
  submit one. The answer is marked with the chat's name wherever it is shown.
  A chat cannot answer an ask with pictures or marks on them, nor close work
  or send it back. The Desk server's own address asks for no token, so a
  program that reaches it can give any chat's name; the name says where an
  answer came from and allows nothing.
- **The machine's processes.** Through `command_change` a connector
  reaches the `process_*` and `service_*` commands as an agent here does
  (AH135): it can start, stop and restart the user's own units and run a
  timer's job now. These commands never stop or restart a unit that holds
  terminal sessions or runs the node, and never act on the system's or
  other users' units.
- **A private workspace's logs are not read.** A private workspace's unit
  shows by its name, state and its own description, with no path in it
  and no project as its owner, and names no path it watches; a transient
  one's description, which is the command it was started with, is not
  said. With no list set, no unit is private. While a list that is set
  cannot be read, no description names a path, no transient unit's is
  said, and every unit is treated as private.
  Nothing under a private root is looked at to find a unit's or a job's
  project. `service_read` refuses (code `private`) the log of a unit it
  recognises as a private workspace's on Context Citadel's list: by its
  name, or by a path in its unit file, folders, environment, sandbox
  paths or commands, and a unit systemd cannot find counts as one. While the list cannot be read
  it refuses every unit's log. Another unit's log lines say `[private]`
  for a path under a private root (whole, to its quote or the line's end,
  also as `~/…` or `~user/…`) and for a word holding a root's folder name
  in any case, escape or punctuation (`"Retreat\x2dGrok"`, `retreats`), and
  so do the systemd lines `event_list` adds to another unit's event.
  `event_list` tells such a unit's events,
  and a private workspace's heavy or GPU job's, by name and state only,
  never with a line it logged, a command or a path, and while the list
  cannot be read it tells every unit and job that way. `timer_list` shows
  a private workspace's timer, or one starting its service, by name, state,
  description and run times only, never its command or a path, and while
  the list cannot be read it shows every timer that way. `heavy_show` gives
  heavy jobs as counts and durations only, so a private workspace's
  jobs show as numbers among the rest. `heavy_list` lists heavy and GPU
  jobs one by one with their project, program and session. A job in a
  private workspace, in a folder above one or in a folder that is not known
  tells its times and sizes only, and so does every job while the list, or
  the record of which folders jobs ran in, cannot be read. No session is
  named, by name or id, that the meter saw under a name holding a private
  root's folder name as a word. What is heavy on the machine
  (`host_show`, the Machine page) gives no working folder for a process
  in a private workspace, nor for any while the list cannot be read. An
  error about the list names only its file, never a root.
- **Confirmation is the client's.** Each command declares its effect, and its
  MCP tool carries it; a command marked as a read must only read
  (`bin/ahjo/tests/effects.txt` is the reviewed list). A client may ask
  the user before a tool not marked read-only; ChatGPT and Grok did not for
  `command_change` on 2026-12-15. The node does not enforce it.
- **A chat's words and acts are marked.** A connector's set starts a
  launch's brief, the text it sends a session and a scheduled prompt's text
  with a line naming the connector and the call. An actor a change names
  (`by`, `actor`, `updated_by`, `author`, a track record's `by`) is the
  connector, and a scheduled prompt's and an issue comment's always are; an
  actor left out is `agent:ahjo`. A Bead names the chat that created it,
  claimed it, commented on it or changed its status. For a change of its
  text, only Ahjo's record of the chats' calls names the chat. A claim made
  for someone names them, and a GitHub issue names the node's user, whose
  `gh` writes it. So an agent, and the user, can
  tell what a chat did from what the user did. A reply
  that answers a menu, and a slash command, pass unmarked, since the program
  must read them as typed (`bin/ahjo/src/lib.rs`, `mark_arrival`).
- **Some files are withheld from chats.** The files and folders in
  `[files] withheld_from_connectors` are neither read, listed, found,
  written, moved, deleted nor reported as changed for a call through the
  door, by their own path, through a link or through the harness's file,
  hook and setting commands, and a folder above one cannot be moved or
  deleted; a path in `served_to_connectors` inside them is served by its
  own path. The record of the chats' own calls, `connector-calls.jsonl`, is
  withheld on every node, whatever the config lists or serves, so that a
  chat's file calls cannot change it; the node's settings are not, unless the
  user lists them. The app, the command line and this machine's agents reach
  all of it as before. This keeps a chat from reading a secret by accident.
  It does not stop a chat that sets out to read one: `session_launch` starts
  an agent that can still print the file (`areas/files/node/src/roots.rs`,
  `withheld_from_connectors`; `bin/ahjo/tests/mcp.rs`,
  `what_is_withheld_from_connectors_is_hidden_from_chats_alone` and
  `the_record_of_the_chats_calls_is_kept_from_them_on_every_node`).
- **An assistant may work from a computer of its own.** Muse does, on one
  that Meta runs. Its GitHub account has no rights on this repository: it
  sends changes from a fork, and an agent on the user's machine reviews them
  and adds them to main. If it holds a key to a private repository, that key
  can only read. So a GitHub key taken from that computer cannot change this
  code. The connector is different: through it Muse may start agents and
  open a terminal on the node, as other chats may. The node refuses a chat
  the files the user has withheld when it asks for them, but not in a
  terminal. There, only Muse's instructions keep Muse from opening those
  files. Its calls are recorded afterwards with their full text, except
  through a private connector, where only the command, the connector and the
  client are logged.
- **An agent that a Desk or Brain server asks has nothing of the user's.**
  Desk's check of an ask, and Ahjo Brain's answer to a question or summary of
  some days, are one answer each from the user's own Claude Code or Codex, and
  what it reads may be written by somebody else. It gets no files, shell,
  settings, instructions or connectors. For a question it gets one set of tools, which
  reads the brain's pages and cannot write or ask again; Desk's check and
  the summary get none. Codex works in a folder that has the
  user's login and nothing else of theirs, and which is its home folder too.
  It still offers its model a few tools of its own, which there find nothing
  to read and nowhere to write. Claude Code tells its model the address of the
  account; it is taken out of the answer unless what it was given had it, or a
  page that the agent read without searching for it. An answer is not used when its
  log shows any other tool, or a step that Ahjo does not know
  (`kit/node-kit/src/agent.rs`). Claude Code and Codex turn their own tools
  off when Ahjo asks, so a new version of either may bring a tool that Ahjo
  does not turn off yet.

## What is recorded and told

What the door keeps and tells is in `kit/node-kit/src/mcp/notice.rs`; its
tests are in `kit/node-kit/tests/areas.rs`.

- **Every call through the door is recorded**, reads too, with its arguments
  as the chat sent them, append-only, in `connector-calls.jsonl` in the
  node's folder. A text longer than 65,536 characters is cut, and the line says so.
  The line also holds the size of the answer in bytes; a read's answer itself is not kept.
  A chat that leaves before its answer stops neither the call nor its line,
  with an idempotency key or without; a change asked again without one is made
  again, with a line of its own. A call that a stopping node or a crash in the
  command cuts off leaves no line.
  Only a set the node's own config names is left out, since its calls can
  hold a private workspace's words.
- **A new client is told.** The door tells apart clients by their set, the
  product their User-Agent names and the Cloudflare Access user. The first
  message from one not seen before, even a read, raises a notice: this is
  what tells the user of a stolen connector credential used from another
  client. A test run on this machine is recorded but not told: it proves
  itself with a secret file in the Ahjo settings folder of the user's account
  on this machine (`~/.config/ahjo`). No chat is given that file when it asks
  for it. An agent or a terminal that a chat has started could still read it,
  but that chat is already in. An address on this machine proves nothing,
  because every chat's calls arrive from one.
- **Nothing else is told.** What a chat did is only recorded, whatever it
  was, starting an agent included. A call that could not be recorded is
  said in the node's log.
- **A notice reaches the user only through the configured notifier**
  (`[node] connectors` `notify_command`). With none configured nothing is
  sent; a notifier that fails is logged, and the user is not told.

## Pages inside the app

- **A web page in Files never gets the node's origin.** It loads from the
  app's own scheme, one site per folder, confined to the folder it was opened
  in ([ADR 0006](docs/adr/0006-web-pages-run-in-a-web-view.md)).
- **A plugin's page has no authority over Ahjo.** It runs at its own
  program's origin and is told only the session in focus and the theme.
  All it hands back is its icon, read as a PNG of one small size
  ([ADR 0007](docs/adr/0007-a-plugin-is-a-page-in-the-panel.md)).

## Credentials and builds

- **Ahjo holds no tracker token.** The node reads GitHub through `gh`, which
  holds the token (`areas/issue/node/src/issues/github.rs`).
- **The repository is public.** `deploy/` holds examples without
  secrets. The secrets, the real hostnames and the user's own tunnel config
  stay outside the repository.
- **A leaked release key is retired, never handed over.** `ahjo upgrade
  --release` trusts only the Minisign key compiled into the build that runs
  it. A key changes through a release signed with the old key whose build
  carries the new one; nothing else hands trust on. A key that leaked, or
  may have, or was lost, cannot use that path, because whoever holds it
  could sign a successor too. Then: the key is removed from the release
  environment and never signs again; a release carrying a new key is
  published, signed with the new key; and the README and that release's
  notes tell every user to install again with the install command, which
  trusts HTTPS and GitHub instead of the old key. Until a machine does,
  it refuses every release signed with the new key and still accepts one
  signed with the leaked key (`bin/ahjo/src/install/release.rs`).
- **Linux releases are signed; Windows apps come from the user's own node.**
  Installing checks the download against the release's checksums; upgrading
  from a release refuses a file whose signature does not match. The
  signature proves a download is the file the release made; it does not
  defend against a release built from bad code. A machine installs and
  updates the Windows apps from a node on the tailnet, and each file is
  checked against that node's manifest before it is put in place. A
  Linux machine that follows a node (`ahjo install --follow`) trusts
  whatever answers at the node's address when it enrolls, as the Windows
  install line does, and records that peer's tailnet name; from then on it
  takes the manifest
  and every build only from the peer Tailscale names as that node, refusing
  any other (`bin/ahjo/src/install/follow.rs`). The follower trusts that
  node as the node trusts the tailnet: what it hands out runs on the
  follower as the user.

## Not defended against

Anyone who reaches the node through the tailnet or Cloudflare Access acts as
the user. The same holds for a Desk or Brain server that other machines may
reach. Ahjo does not defend against a compromised machine on the tailnet,
a stolen Access identity used from a client already seen, or an agent misusing
the access it has on the machine.
