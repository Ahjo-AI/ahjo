# Ahjo

This file builds on [`/srv/GLOSSARY.md`](/srv/GLOSSARY.md), the words every
project shares: user, relay, run, step, seat, gate, judge, attempt, comment,
agent, saved agent, harness, session, conversation, node, environment, issue
and the rest. Read that file first. This file never redefines a word in it and
holds only Ahjo's own words, for all three apps: Swarm, Brain and Desk. One
word means one thing, everywhere: in a command, in a saved file and on the
screen. A word keeps the same name in all three; only the casing changes, as
in `issue_id` and `--issue-id`. Words under _Avoid_ are old names; search maps them to the word here.

## Code

**Area**:
A division of Ahjo's code under `areas/`, such as terminals, files or relays,
with a contract, a node side and an app side. Korpi uses the word differently
(`/srv/GLOSSARY.md`, Same word).

## Relays

**Card**:
Anything on a relay's board: an input, a step, a gate, a limit or an end.
_Avoid_: node

**Command step**:
A step with no seat that runs one command line in its folder; what it printed
and its exit code are its output.
_Avoid_: script step, shell step

**Formation**:
How a step's seats work together: one agent alone (solo), agents side by side
(peer), or one agent leading others (orchestrated).
_Avoid_: type

**Lead seat**:
The seat whose agent leads the others in an orchestrated step.
_Avoid_: controller

**Plain agent**:
A seat's agent with no saved agent: the harness, model and effort the seat
names, and nothing kept from before.
_Avoid_: vanilla

**Gate kind**:
A code check (`code`) or a judge (`judge`). Only a judge can pick.
_Avoid_: step, human (as a gate kind)

**User channel**:
In older runs, how a gate asked the user for a decision.
_Avoid_: human channel

**Limit**:
A card that caps a step's or a whole run's attempts, seconds or tokens. When
it is spent the run fails and names the cap, or the best judged attempt goes
on; it never waits for a person.

**Wire**:
A line on a relay's board that carries what one card makes to the next.
_Avoid_: connection, edge (for a wire)

**Annotation**:
A remark on a relay, a card, a step's seat or port, or a wire that explains
its shape (kind `annotation`), such as what the relay is for. It is never
open. A comment is kind `change`.
_Avoid_: note (for an annotation), intent note

**Reply**:
One thing said in a comment or annotation, the first being the remark itself.
It belongs to whoever wrote it.
_Avoid_: entry

**Reason**:
The words you give when you stop or resume something.
_Avoid_: response

## Agents and sessions

**Track record**:
How a saved agent has done, in plain entries that agents and the user write:
when, by whom and what.
_Avoid_: notes (for this)

**Quota**:
How much of a harness's plan is left in a window (the week, the five
hours) and when the window fills again. The Sessions rail shows it at its
foot; `harness show-quota` reads it.
_Avoid_: usage limit

**Session commands**:
`session launch` starts a session, with a brief when an agent is to work in
it; `session show` says where the agent in any session is; `session reply`
answers it.
_Avoid_: session stem, handoff (for these)

**Attention**:
What needs the user across sessions, relay runs, scheduled prompts, issues
and the Desk's open asks, in one read: `attention_show` (`ahjo attention show`).

## Desk

**Stored answer**:
An answer the user keeps on the desk without sending it. Until they send or
discuss it no agent sees it, and to every agent the ask is open. Storing
again overwrites it. What is typed on one device and not stored is no stored
answer.

**Discuss**:
To share stored answers with one session as the user's thinking. They stay
stored, and nothing is decided or started.

## Brain

**Inbox**:
What has been put into a brain and is not filed yet: a thought, a link or a
file.
_Avoid_: intake, mouth

**Original**:
A thing put into a brain, kept whole as it came. A record
(`/srv/GLOSSARY.md`).

## Scheduled prompts

**Scheduled prompt**:
A prompt sent into sessions on a schedule of its own.
_Avoid_: task (on its own)

**Scheduled send**:
One time a scheduled prompt is pasted into its sessions, when its time
comes or at `scheduled send`.
_Avoid_: run (for this)

## Processes and Machine

**Process**:
Something set up to run on this machine without anyone starting it: a
service, a scheduled job or a Windows-side task. Not one running program. A
scheduled job is also an Operation. The Processes page lists them by owner.

**Machine**:
The Ahjo Swarm page about this computer's load, health and software; the
computer itself is a Device.

**Timer**:
A systemd timer of the host's own, the user's or the system's, as Processes
lists it: its unit file under `~/.config/systemd/user`, `/etc/systemd` or
`/run`, made by `systemd-run` (transient), or named in the boot record. It
starts a service at its times. The distribution's timers, under `/usr/lib`,
are not the host's own unless the boot record names them.

**Activation**:
One time a timer starts its service: a past one as the journal recorded it,
with how it ended, or a coming one at a time systemd gives.
_Avoid_: run (for this)

## Operations

**Operation**:
Something a node does on its own at a time: a scheduled prompt or a timer.
The Operations page shows them on one calendar, each kind read from the area
that runs it. A relay run is not one: an agent starts it on purpose, and it
shows on the Relays page.

**Occurrence**:
One time an operation happened, is happening or will happen: a scheduled
send or a timer's activation. A day of an operation with more than twelve
is frequent: the page draws it as one band with its counts, and places
the newest twelve of its failures one by one. Which days are frequent, the
operation's owner says.

## On screen

**Panel**:
The one column at the edge of the window. What a page opens next to itself
stands there in a tab of its own, and so does a plugin's page. What is there
for one act, Send or a relay's card, stands under the tabs without one.
An issue or a file merely clicked has its name in italics and gives its tab to
the next one clicked, until it is kept. The panel splits into parts one above
another, each with its own tabs, and what is clicked in one opens in another.
The user may have several, each with a name at the right of the app's bar: a
press on it shows that panel or hides it, one shows at a time, and each keeps
its tabs and parts. In
code, `Host::show_panel` with a `PanelView` (ADR 0011).
_Avoid_: dock, drawer, side panel, edge panel, beside view, view beside, beside panel

**Plugin**:
An outside program the config names in `[plugins]` with the address of a
page it serves. Swarm shows that page in the panel and tells it the session
in focus and the theme; it never starts or watches the program (ADR 0007).
_Avoid_: add-on

**Side section**:
A page's part of the left column, which is on every page. Sessions' list is
one, shown on every page. In code, `Host::lend_side` with its `SideOn`.
_Avoid_: side panel

**Popup**:
A small menu, question or form that opens against what you clicked, which stays
outlined while it is open, and closes with Escape. In code, `Host::popup`.
_Avoid_: popover

**Layer**:
Something that covers the whole page or window for a moment, such as Overview,
Peek or a rename, and closes with Escape.
_Avoid_: overlay

**Peek**:
A session's terminal laid over the page, usable as in its own window. A
session started from another page opens there, after its start form.

**Overview**:
A layer showing every session as a card with its screen.

**Beside**:
Next to something without covering it.

**Web page**:
A `.html` file in Files, shown running rather than as text, with its source a
switch away. It loads only from the folder it was opened in.
_Avoid_: preview, prototype view

**Send**:
Send to Session: handing a reference, a message and attached files to one or
more sessions, from the panel.
_Avoid_: drawer, Send drawer
