# Ahjo

**Ahjo is an exceptional place for agents to work and for the user to work with
them.**

Ahjo has two customers. An agent needs to understand the situation, act on it and
find out whether the action worked. The user needs to see what is happening,
explore an idea, judge the result and change direction easily. Both should be able
to pick up the same work wherever they are.

## What working together feels like

You are talking to an agent about a game. It builds something you can play. You
notice that the first minute is confusing. You can point to the moment, discuss it
with another agent and try the change. The agent can find the build, see what you
saw and check its work. You can spend the conversation talking about the game.

That is a good test of Ahjo. How much time did either of you spend finding the
right session, moving files, reconstructing a decision or figuring out whether the
build was current? Where did you get stuck? What was a pleasure to do?

## Three apps, one kit

**Swarm makes tmux sessions great.** Start an agent in the right place in seconds.
See its work, read the files it changed, understand its instructions and intervene
while the work is still easy to steer. Return to the same live session from
another place. An upgrade leaves it running.

**Desk brings the work to you.** See the actual choices, mark a picture, try a
build, read a proposal or answer in your own words. The answer reaches the agent
that asked. You can use a browser on your phone or the richer desktop app.

**Brain lets you explore what we know.** Start with our current understanding.
Follow the evidence back to a decision, a conversation or an experiment. Take what
matters into the session where you need it.

Desk and Brain each work on their own. Swarm can show them as plugins. Swarm has
no Brain tab. Its Brain panel (Ctrl+Shift+B) lets you search, read and send a page
to a session.

## Meet agents where they work

A terminal agent uses the `ahjo` command. A connected agent in ChatGPT, Muse or
another supported client uses the tools its connector exposes over MCP. It can do
the work there or hand it to another agent. A conversation that starts and
finishes in a favourite chat is a success for Ahjo. The aim is for each client in
the inner ring (ChatGPT, Grok, Claude, Gemini and Muse on the user’s own
subscriptions) to be able to get all meaningful work done this way.

Every meaningful action in Swarm has a command. Purely visual gestures are the
exception. Commands use names an agent can discover and return enough information
to tell what happened. When a natural name fails, improve the tool. For example,
`claude` finds the `claude-code` harness. A setting has one source, visible in the
app and editable by an agent.

Swarm uses the access the agent already has on the machine. A client makes changes
through a dedicated tool or the shared change command. Swarm identifies what the
chat said and did. Swarm tells the client which commands make changes. The client
decides when to display a confirmation. The user decides what the agent may do.

## What deserves to be built

Start with what a capable agent can do today. Look for the missing capability that
makes a job hard, unreliable or impossible. Give agents a few dependable tools
they can combine in ways we did not anticipate. Do not add a feature that does
only one job.

After a restart, a list of saved conversations and a way to resume each one can be
enough for an agent to restore the work you want. Keeping a live session intact
through an Ahjo upgrade is a guarantee the software itself must provide.

Build an interface when seeing or handling something directly makes it easier to
understand, decide or enjoy. You should be able to notice something worth
investigating without knowing in advance what to ask.

## What Swarm must do well

The command-line agents Swarm launches stay in tmux. Agents can read each other’s
sessions. Each tab serves one purpose, as described in `DESIGN.md`.

- Keep terminals readable, handle keys faithfully, send to the intended session
  and show agent activity across tabs and windows.
- Show files and open work alongside sessions. Let people inspect and edit the
  instructions, skills, hooks, tools and settings that shape an agent. Keep saved
  agents and their track records.
- Operations, Processes and Machine show scheduled prompts, timers, services,
  failures, restarts, load, software and machine health. Host
  manages disk cleanup and admission for heavy jobs. Installation, upgrades and
  operations leave sessions running. See `areas/host/README.md`.
- Let the user compose work into a relay and inspect the evidence from every
  attempt. A check or judge evaluates the evidence. The result matters when the
  recipient accepts it. A relay never waits for a person. When the user
  must decide, the run ends with a Desk question.
  The owner decides how to proceed once it is answered. The issue records whether
  the work is done.

Swarm has completed the desktop transition when it covers the previous desktop
work, Archon is off and CHROTE serves only the phone. People should be free to
choose where to work each day. Swarm keeps no compatibility with the old
tools.

Windows terminals, relays across devices, moving files between devices and an
agent arranging the user’s view come after that transition.

## What a relay preserves

A relay records the steps, the seats that staff them, the evidence each leaves,
the gates that judge it and the limits on a run. Keep the evidence of failed
attempts too. Prefer what the work shows over a seat’s own report. Code checks
what it can. A judge reads the rest against a short list. Taste and direction
belong to the user.

Improve a relay by how much accepted work it produces for the time, tokens and
attention spent. Each seat names the skills it uses and says only what the relay
changes about them. Lessons about the work go to the Brain. Lessons about how to
compose it go into the next revision of the relay. The owner reads the user’s
answer and decides whether to start another run. Athena can nudge the owner when
work stalls. It neither owns nor routes the work.

## Boundaries

Keep areas independent and easy to extend. A local program can join the panel as a
plugin (ADR 0007), with the session in focus. Identify resources by node and local
ID so the system can grow across machines.

Swarm leaves the operation of resident agents to their owners. Each brain
determines what it holds and how it is tended. Phone access is through the browser
and connected clients. A native phone app is outside the scope.

Build for the author and write for any user. A developer should be able to install
Ahjo with one command, with the Ahjo programs in one download, using their own
agents and ordinary tools such as Git, tmux and Beads. Their work, knowledge and
decisions belong to them.
