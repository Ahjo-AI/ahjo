# Report anything on screen from Swarm

While Swarm runs on Windows or X11, it takes one global key from the system
(`bin/ahjo-swarm/src/global_key.rs`, `x11.rs`): the one the user gave the report in
Settings, given back while shortcuts are off. When another program has it, or
the system hands no key over, as Wayland, Settings says so and the key works inside
Swarm's window only. The key freezes the monitor under the
pointer before anything draws, and opens the pin layer over it
(`kit/app-kit/src/pin_layer.rs`), where the user points at what the report is
about and writes a line. The node keeps each report whole, its picture when
it has one and its facts (`areas/issue/node/src/reports.rs`), and files it at
once as an issue in a project's store, where that project's lead reads it.
The project is the one named in the pinned window's title when exactly one
is, or the one the user picks; with neither, filing lists the projects first
(`areas/issue/app/src/report.rs`). A project the asking page names
(`Ask::Report`, by name and node) comes before the pinned window's; the report
still says where its guess came from, and the user can still change it. The
node refuses a report with no project, so an older app or another caller fails
loud instead of leaving it unread.

We chose to keep the key and the capture in Swarm because Swarm is open
whenever the user works and already has what a report needs: the link to the
nodes, their projects and Update. We chose to keep the report whole beside
its issue so whoever takes it up needs to ask nothing.

Every report goes to a project because a report nobody reads is lost. An
earlier version let a report wait unsorted until someone named its
project. Nobody did: six waited for up to five days, unread, until the user
asked whether they had landed (ahjo-ldxz). Choosing a project costs a
second, and only when the window did not name one.

A report never carries a private workspace's screen (ahjo-dgkg). Its issue
goes into a project's store, which may be pushed, and is read by that
project's agents, who are outside the workspace. A session's node lists it
as private when its folder is at or below a root in the list that Context
Citadel's transcript readers share (`[terminals] private_workspaces`, which
has no default).

What the picture shows decides, not which session is focused: focus is only
what the user clicked last (ahjo-qcuw). The Sessions page publishes which
sessions' words it draws and where: the windows of the tab shown, a question
or report in the left column, Peek, Overview, the output search and a drawn
diagram, in its panel or handed to Send
(`areas/terminals/app/src/ui/drawn.rs`). The Relays page says the same of
the live sessions whose screens a step's panel draws. As the report opens,
the sessions drawn in what the window shows at that moment are the ones the
picture shows. A picture of the whole monitor shows them only when Swarm's
window is on that monitor and no one solid window covers it, both just
before and just after the picture is taken; where the pin stands does not
matter, because the whole monitor goes. X11 does not tell Swarm which windows
show, so there every picture counts as one that may show them: they are
checked the same, and the report names them as sessions that may show. With no
window titles there, no project is guessed from one. The node of each is asked again
whether it is private, by the folders its panes are in now (ahjo-l7r2), and
filing waits for the answers. A session that has ended, its last screen
kept, is one no node can say this of. If one is private, or its node does
not list it or does not say, or the Sessions page has not yet said what it
draws, the report leaves out the picture and that session's name and says
why, and the report box says it before the user files. The pins and the
user's words still go.

No report reads or carries a conversation's text (AH137). It used to carry
the focused session's last lines, which had often nothing to do with what
the report was about. The node drops those lines when an older app still
sends them. The names of the sessions the picture shows go, those that are
not private. The focused session is not named for being focused.

The user chooses the type of issue a report becomes, a task unless they
change it (AH137). A report that names no type, as an older app sends it,
becomes a bug as before.

## Considered options

- **A separate always-on program for the key and the capture.** It would work
  while Swarm is closed or hung, which is when a report about Swarm is most
  wanted, but it would duplicate the node link, projects, install and
  updates. It stays the way out if that cost turns out to matter.
- **Capturing only the window pointed at.** A report is often about two
  windows at once, and the user's own agents are its only readers.
- **The system's screenshot tool, then paste.** No pins, no project, no
  window facts, and more steps.
- **Unsorted reports, sorted later.** Fast to make, but nobody owns the
  sorting, so they went unread.
- **Filing an unsorted report into Ahjo's own store.** It would reach a
  reader, but Ahjo's lead would sort reports about every project, and the
  app would have to know which project is Ahjo's.
- **Starting an agent on every report.** A project's lead decides when a
  report is worth an agent.
- **Covering the private session in the picture instead of leaving it
  out.** The app does not know where the session's tile is on a picture of
  the whole monitor, and a cover that missed would leak the screen.

## Consequences

- Global reporting depends on Swarm running. Ahjo Brain and Ahjo Desk
  register no key of their own.
- The kit has a pin layer, a frozen picture in a window of its own.
- Swarm can tell only of the sessions its own window draws. These still show
  in the picture: a private session in another program's window; its report
  in a notification on the desktop; a private workspace's file or issue; what
  a relay run keeps of a closed session's conversation; and a private
  session's bare name (in the left column, a tab or a message). A pin names
  the title of the window under it. The user sees the frozen picture before
  filing and can file the report without it.
- A surface that starts drawing a session's words must be published as
  `drawn.rs` and the Relays page's `publish_seats` do, or the picture can
  show a private one. A test (`bin/ahjo/tests/layout.rs`) fails when another
  file starts to read a session's words.
- The picture is left out more often than strictly needed: for a row or
  card scrolled out of sight, for a window seen only at its edge, and for a
  window behind a program not known to be solid, such as a terminal that may
  have a clear background.
- What moves in the instant of the key press can be missed: a window that
  uncovers Swarm and covers it again while the monitor is copied, Swarm
  still fading as it is minimized, or the last frame of a tab just left.
- A session that has left a private workspace may still have its words on
  screen. One started there stays private; one that only visited does not.
- An app newer than a node leaves the picture out wherever a session of that
  node shows, until the node is updated too.
