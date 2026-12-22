# Ahjo Swarm

> Ahjo Swarm makes tmux sessions great.

This file says what Ahjo Swarm is for and when it is finished. Read it before
you decide what Swarm should do.

Ahjo is three apps built on one app kit: Swarm, Brain and Desk. Swarm was
called Parvi, which is Finnish for a swarm: many machines moving as one.

## What it is

With Swarm you can:

- launch an agent in the right place in seconds;
- see what every agent is doing;
- see what shapes each agent;
- see what work is open;
- chain agents into relays.

The agents are command-line programs that run in tmux, and they stay in tmux.
tmux lets you reach one session from many places, and it lets agents read each
other's sessions.

Each tab has one purpose and serves that purpose as well as it can. `DESIGN.md`
says how.

## A few pieces, many shapes

Build Ahjo from a few general pieces that combine into many shapes. Do not add
a feature that does only one job. This is why Claude Code works so well: it is
built around bash, one general tool that an agent combines in endless ways.

## You and your agent, side by side

Swarm is an app for you and a command line for your agent, and both work on
the same things. You work in the app. An agent on the same machine works
through the `ahjo` command and can do everything you can.

- **Every capability has a command.** Anything you can do in the app, an agent
  can do with an `ahjo` command. Only a purely visual gesture needs no command.
- **Agents do the big jobs; Swarm gives them simple tools.** An agent does a
  job by running a few `ahjo` commands in a row. Do not add setup screens or
  rule systems for one kind of job.
- **The natural name works.** When an agent calls a command or names a thing
  by the name it would naturally reach for, that call succeeds: `claude` finds
  the `claude-code` harness. A failed call that only says the name is wrong is
  a bug in Swarm, not in the agent.
- **One configuration.** Every setting lives in one place that an agent can
  edit. The Settings page shows the same settings.
- **No permissions inside Swarm.** An agent has the access it already has on
  the machine. Swarm adds no permission checks of its own.
- **Easy to change.** Each area stands on its own and plugs in at one place.
  So a new idea becomes a request to an agent. Another project's program
  joins as a plugin: the configuration names the page it serves, and Swarm
  shows that page in the panel with the session in focus (ADR 0007).

## Relays

A relay holds how one kind of work is done: its steps, the seats that staff
them, the run evidence each step leaves, the gates that judge that evidence
and the limits that bound it. A run is one time it is carried out. Each
attempt in a run keeps its run evidence, a failed attempt too.

A relay is also what we improve. A good relay ends with results that are
accepted, such as a change that holds on main or a page the user keeps,
for as little time, tokens and attention as it can. A run that ends `done`
and a gate that passes are steps towards that, not the same thing.

A gate trusts what the run can show over what a seat says of its own work.
Code checks what code can check, and a judge reads the rest against a short
list. Taste and direction are the user's to decide. A relay never waits for a
person. When the work needs a decision from the user, the run ends with a Desk
ask. The owner reads the answer and decides whether to start another run.

`/srv/AGENTS.md` says where each kind of information belongs. A relay holds
only how its work is composed. When a run serves an issue, the issue, not the
run, says whether the work is done. A seat's brief names the skills its work
needs and adds only what this relay changes about them. What a run teaches
about the work goes to the brain; what it teaches about the composition goes
into the relay's next revision. Athena notices work that has stopped moving
and nudges its owner; it neither owns the work nor routes it.

## What "finished" means

Swarm is finished when both of these are true:

1. The user works in Swarm alone.
2. Archon is switched off, and CHROTE runs only for the phone, which Swarm
   does not cover.

Judge Swarm by what the user can do and how it goes for them. They can do
everything they did before, with the best experience and the simplest solution
we can build. Swarm keeps no compatibility with the old tools.

Swarm must cover these areas:

- **Sessions.** The launcher; sessions, tabs and windows; Send to Session;
  keys that leave the terminal its own; sizes that stay readable; agent events.
- **Files and Work.** What agents wrote and what work is open, shown beside
  the sessions.
- **Harness and saved agents.** What shapes an agent started in a folder: its
  instructions and where they come from, skills, hooks, settings and tools.
  You edit each of these where you see it. A saved agent keeps a setup that
  works, and its track record says how it has done.
- **Operations, Processes and Machine.** Scheduled prompts and the rest the
  machine does on its own (timers) in time; everything set up to run on the
  machine and what changed, failed or restarted; the machine's load, health,
  software and install and upgrade. None of these ever stops a session.
  Host, the area behind Processes and Machine, also cleans up the disks and
  decides when each heavy job may run. `areas/host/README.md` says what Host
  is for and what good looks like.
- **Relays.** A relay lets one user get much more done. You define a
  graph of work for several agents, set up what it needs, start it, and come
  back to the result. A relay never waits for a person. When the work needs a
  decision from the user, the run ends with a Desk ask. The owner reads the
  answer and decides whether to start another run.

## After that

These come after Swarm is finished:

- Windows terminals;
- relays across devices;
- moving files between devices;
- an agent arranging the user's view.

There is no phone app. A client in the inner ring (ChatGPT, Grok, Claude,
Gemini and Muse on the user's own subscriptions) reaches Swarm through MCP. It
is meant to get everything meaningful in the ecosystem done, itself and by
handing work to agents. Today each connected client uses its connector's tool
set: a change runs through a tool of its own or through the one change command.
Swarm tells the client which commands change something; whether the client asks
the user first is up to the client, and some do not. What a chat says and does
is marked as the chat's.

The data model is built for a fleet of machines from the start. Every resource
is named by its node and a local id. So these can be added without rebuilding
what exists.

## Not Swarm

One thing is not Swarm's job:

- **Resident agents**: agents that live on the machine and keep running on
  their own.

Ahjo Brain and Ahjo Desk are separate products, each with one purpose and
each useful without Swarm:

- **Ahjo Brain** is for exploring what we know. It provides the mechanisms;
  what a brain holds and how it is tended belong to that brain.
- **Ahjo Desk** is the shared place where an agent publishes something, such
  as a picture, a video, a rendered page or a question. The user answers
  freely, in their own words and by marking what they see. A browser is
  enough to answer, on a phone too; the Desk app is the richer place to
  answer at a desk.

Used together they connect: a relay ends in a Desk ask, an answer reaches the
session that asked, and agents read the brain through `ahjo brain`.

Both apps look like Swarm, and Swarm does not build them in. Like any local
page the user names, either may be a plugin in Swarm's panel.

Swarm has no Brain tab. Swarm's agents reach the brain through `ahjo brain`.
In Swarm, Ctrl+Shift+B opens a Brain panel at the window's edge, beside the
terminals. In that panel you can search the brain, read a page and send the
page to a session.

Ahjo is built for its author and written for any user. The first it is made
adoptable for is a developer who runs coding agents on their own machine and
installs Ahjo with one command, by hand or through their agent. Ahjo's own
programs come in that one download. They rely on tools such a developer has
or installs in minutes: Git, tmux and Beads; the optional parts use the
user's own coding agent. What a user keeps in Ahjo (their brain, their asks
and answers, their issues) is theirs and never part of Ahjo.
