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
(`Ask::Report`, by name and node) comes before the pinned window's; the
report's tip still says where its guess came from, and the user can still
change it. The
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

The user chooses what goes, and the screen itself shows it: what is lit goes,
what is dark does not (ahjo-qcuw, ahjo-xfgl). A drag lights an area and
darkens the rest. An area goes alone, cut to the edges he sees: nothing else
of the screen leaves the app, and no session or window title is named, since
those stand outside the area. The title may still suggest the project, inside
the app. Any drag marks an area, one along a line of text too: only a click
marks a spot. A spot stands on a screen that goes whole and bright, and each
pin names the window under it. "Whole screen" sends it with no spot, and "Only
a note" darkens all of it and sends his words alone. Areas and spots never
mix: an area takes the place of spots, and a click in the dark does nothing,
so only a drag or a button ever sends more. Taking the last mark away, or a
drag taken back to where it began, chooses nothing. A picture that could not
be shown to him does not go. The button that files names what goes ("Send this area"), the raven
flies off with that picture itself, and the status line shows small copies of
what was sent, and how many areas when it cannot show them all. Perttu picked this on 2026-12-23 (AH225) over a letter the
pieces are put into and a bar of three choices. When an area's picture
cannot be kept, the report and the status line say so and the whole screen
does not go in its place. Perttu, on 2026-12-23: "In the raven filing system I choose the area of
the screen I send or whether I send the full screen or only a note. Yes? So
even if there is something private on the screen its not filed unless I
specifically select for it."

Nothing else decides for him: a report checks nothing for privacy, leaves
nothing he chose out and waits for no node's answer. The same day he said: "I
do not understand why we need this. When I file something I choose what I
submit and I do not need any process to remove any data for me. I am in
control of what I file and to whom." Until then a report left out its picture
and the session's name when a private workspace's session was, or might be, on
screen (ahjo-dgkg). When a picture could not be taken or kept, the report says
why.

The Sessions page publishes which sessions' words it draws and where
(`areas/terminals/app/src/ui/drawn.rs`), and the Relays page those of its open
step's live seats. When the whole picture goes, the report names the ones on
the page, panel and layers Swarm's window had open. They are facts about that
window, as its page and panel are: another program may stand in front of it.

No report reads or carries a conversation's text (AH137). It used to carry
the focused session's last lines, which had often nothing to do with what
the report was about. The node drops those lines when an older app still
sends them. The focused session is not named for being focused.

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

## Consequences

- Global reporting depends on Swarm running. Ahjo Brain and Ahjo Desk
  register no key of their own.
- The kit has a pin layer, a frozen picture in a window of its own.
- A report can carry a private workspace's words into a project's store, which
  may be pushed and is read by that project's agents. That is the user's
  choice, made as he files.
- Until 2026-12-27 a node still said which sessions were private, for apps
  from before this decision. Since then Ahjo knows no private workspaces
  (ahjo-88tt.27).
