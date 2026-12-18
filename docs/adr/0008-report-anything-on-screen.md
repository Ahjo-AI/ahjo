# Report anything on screen from Swarm

While Swarm runs on Windows, it registers one global key with the system
(`bin/ahjo-swarm/src/global_key.rs`). The key freezes the monitor under the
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
Citadel's transcript readers share (`[terminals] private_workspaces`,
`/srv/context-citadel/lib/private-workspaces.json` by default). When the
focused session is private, or its node does not list it or does not say,
the report says only why the focused session was left out: no name and no
picture, because the picture may show the focused session.
The pins and the user's words still go.

No report reads or carries a conversation's text (AH137). It used to carry
the focused session's last lines, which had often nothing to do with what
the report was about. The node drops those lines when an older app still
sends them. The focused session's name still goes, as a fact about
the window.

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
- Swarm can tell only its own focused session. A private session in
  another window, or in a tile that is not focused, still shows in the
  picture, and a pin names the title of the window under it; the user sees
  the frozen picture before filing and can file the report without it.
- A report made on another page loses its picture while a private session
  is the focused one, though the picture may not show it.
