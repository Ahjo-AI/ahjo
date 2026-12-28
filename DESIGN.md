# Design

This file says what Ahjo should be, and lists the principles every screen
follows. Read it before you change anything on screen.

- `VISION.md` says why Swarm exists.
- `ARCHITECTURE.md` says how Ahjo is built.
- `GLOSSARY.md` defines the words used here.

Change this file only when the design changes. Open questions and work in
progress belong in Beads and on the desk. The user's own words behind these
principles are in the brain: the `interface-taste` page and the Ahjo desk
records.

## Three apps, one family

- **Ahjo Swarm** is the workspace for tmux sessions. In Swarm you:
  - start agents in the folder where they belong;
  - see and reach every session;
  - see what shapes each agent, and what work is open;
  - chain agents into relays.
- **Ahjo Desk** is where an agent shows the user something real. The
  user answers in their own words.
- **Ahjo Brain** is where we explore what we know and add to it.

The three apps share one look and one kit. Each app also works on its own.

Agents make things through the command line. A person uses the apps to
understand what agents made, and to make small edits in the place where they
read.

## What they are made of

- A **relay** is a plan of steps, gates and ends. An agent writes it as a
  document, and a person can understand it at a glance.
- A **step** is one piece of the work, done by **agents** sitting in its
  seats, who work on an **issue**, or by one **command** it runs.
- A **gate** checks the work between steps. When several steps did the same
  work side by side, the gate chooses the best result instead. Code, a judge
  (an agent) or both decide whether it passes. Only a judge can choose among
  several results. A gate has three parts:
  - a condition;
  - who decides it;
  - for each answer, where the work goes next.

  Only the chosen result goes on. The others are kept to look at. Desk is one
  possible end of a relay. Other paths can end without an ask.
- An **agent** is a model at work in a harness. A **saved agent** is an agent
  setup kept for reuse. It is made good and keeps getting better: its **track
  record**, written beside it, says how it has done. OpenAI models run in
  Freehand unless Codex is chosen; Codex stays a choice everywhere (AH90).
- A **run** is one time a relay is carried out.
  - The run's agents work in ordinary sessions. The user can talk to them
    while the run is going.
  - A step's seats share one workspace. They keep that workspace when the step
    is tried again.
  - When the run ends, it closes its sessions. It keeps them only if the
    user started it with the option to keep them.
- A **limit** caps the attempts, time or tokens of a step or a whole run.
  When it is spent the run fails and says which cap it used up, or, where a
  judge compares attempts, the best goes on. It never waits for a person
  (AH160).
- A **comment** is a thought that the user or an agent leaves on a relay, a
  card or a wire. It stays open until a reply resolves it. An
  **annotation** explains the relay's shape and is never open.
- A **desk ask** puts something real in front of the user, such as
  pictures, a clip, a page or a document. It carries the agent's reasoned view
  and waits for the user's answer.
- **The brain** keeps three kinds of thing:
  - **originals**, which never change, and are deleted for good only by the
    user's own command (AH257);
  - **extractions**, which models can write again;
  - **understanding**, which is edited with care.

## Principles

**One purpose per surface.** Give every app, page and panel one question to
answer, and shape it for that question alone.

- When the question is about time, use a chart.
- When the question is about a flow, use a canvas.
- When the question is about a session, use a terminal.

A page that could be any page is not finished. The first screen answers its
question without a click. The next step is one action away.

**Understanding comes first.** A person sees at a glance what is in front of
them: what a relay does, what changed, and what is being asked. Draw each
thing so it looks like what it is. A gate looks like a gate, a loop looks like
a loop, and a choice looks chosen.

**Everything earns its place.** Show a thing only if it does at least one of
these jobs:

1. **Informs**: it tells the user something they would not otherwise know.
2. **Is acted on**: it is the thing they act on.
3. **Delights**: it has character, play or a beautiful detail. Delight is a
   reason on its own, not filler.

Remove filler that says nothing. Examples of filler:

- a label that repeats what the layout already shows;
- a small line of text above a title;
- helper text for a control everyone knows;
- a decorative dot.

**Show, then say.** Draw what someone did. Write what someone says, under that
person's name. Show a choice through how the chosen thing looks, not with a
tag beside it.

**Understand change; approve nothing.** Show the user what changed and who
changed it, as a difference they can read. Never ask them to sign off on edits.
When a decision really is theirs, make it a part of the plan, in the place where
that decision belongs.

**Free expression.** The user answers in their own words and by marking what
they see. A comment can go on the relay as a whole, so they never have to pick
a card before they say something. Never force them into a form, a fixed set of
options, or a structure they did not ask for.

**Never disturb the work.** Anything that opens beside the work, such as the
panel, follows these rules:

- It makes room for itself: the windows get narrower.
- It never covers the work and never moves anything.
- It takes the keyboard only when the user opens it.
- When it takes the keyboard, it puts the keyboard into what they came for.
  Example: when Ctrl+Shift+B opens the list, the search gets the keyboard;
  when Ctrl+Shift+B reopens a page, the reader gets it.
- It never holds on to the keyboard. A click on the work takes the keyboard
  back to the work.
- When it closes, the keyboard goes back to the work.
- Hiding it loses nothing: it comes back with its tabs, each as it was left.
  Closing a tab asks first when it holds unsaved work.

A session is shared with its other clients (the phone, other apps), and
resizing its terminal window reflows its program for all of them. So a
terminal window changes size only when the user acts: they open or put away
the panel, for example when a path they click, Send or an item's card opens
it, or they drag an edge. Their own click or typing in a terminal may take
its size back from another client. What an agent opens or sends never changes
it (a zoom or font size setting it edits does): what an agent opens in a
closed panel waits there, and the panel stays closed and shows that something
new waits in it. An open panel may change what it shows. A page showing,
another tab of the panel and Peek never resize it. The panel still makes room
rather than covering the windows, because what it shows is used while working
in a terminal.

When a column or the whole window changes size, a scrolled page, list or
text keeps the user's place: the line or item at the top stays at the top,
and one scrolled to its end stays at its end. A terminal is not one of
these: its program decides what it shows at the new size.

**Act where it is.** When you start an action from a thing, the action happens
at that thing. The user's eyes and hand stay where they were.

- A rename edits the name where the name is shown.
- A small form or menu (a popup) opens against what you clicked, which stays
  outlined while it is open. It moves as needed to stay on screen. On empty
  ground there is nothing to outline: its corner stands where you clicked.
- The form needs no title, because its place shows what it works on.
- The form may cover neighbouring things, but never the work.
- Only a decision about the whole window opens in the centre.
- What a thing is and what can be done with it opens in a details card
  beside it, opened by a click on the thing. Long reading and editing go to
  the panel:
  - On a run's board, a gate, an end or the run's start is read whole in
    its card, and a step's long reading opens in the panel through the
    card's Open.
  - A card on a relay's own board opens its editor in the panel.
  - A row of the Issue panel's tree opens its item's card, and the card's
    Open reads the item in a tab of the panel. A Bead id pressed in a terminal opens
    straight in the panel, since that is reading.
  - Operations shows its prompts and timers in cards, and opens the editor
    where the card stood; on its page nothing of it opens in the panel.
    Beside a session the panel shows what is going to be sent to it, and
    takes a new prompt there.
  - A page whose detail already stands beside its list (Issues) keeps it
    there and needs no card. Machine's column opens Software and Disks in
    cards beside it.

**Fast and forgiving.**

- A click snaps: the user is there at once. No transition, fade or pause
  stands between them and where they go. The one exception is the Desk's
  Send, Drop and Undo, below: there the user did not choose where they go
  next, so the motion shows them.
- A page shows what it already has at once, then fills in the rest.
- Every search shows results as you type, and forgives a mistyped letter.
- The same gesture does the same thing everywhere: one way to find, one way to
  send, one way to zoom.

**Designed before it is built.** A new surface starts from its question, its
one action and how it should feel, and is made as a mock before anyone builds
it (the shared `surface-design` skill). A surface laid out from its commands
comes out as any page.

**Reviewed before it is shown.** Someone looks at every screen before it
reaches the user. A person, helped by cheap checks, looks at every picture
before it is sent.

## Look and feel

- **Odin's ravens.** Huginn and Muninn are thought and memory: they fly out and
  report back. They give Ahjo its art and its own dark themes. Empty places
  show the ravens' art. Ahjo also has the light and dark themes people know
  from their editors. Every page must read well in every theme.
- **Colour has fixed meanings, and everything else has character.** Five
  meanings each keep one colour in every theme:
  - action and focus;
  - done;
  - failed;
  - needs the user;
  - running.

  Never use one of these colours for anything else, or another colour for one
  of these meanings. A world keeps the last four and gives action and focus
  its own light (the low sun, the ember, gold leaf), so the buttons belong to
  the painting (AH58). Everything else is free: surfaces, paint, texture, light,
  type, motion and sound are there to make a place feel like itself and make
  the user glad to be in it.
- **Each project is a world.** When the user works on a project, they should
  know whose it is without reading a label: Korpi feels like the woods with
  Ahti, Ahjo like the forge, AgentQuest like the party's road. A project brings
  its own art, palette, type and air (embers in the woods, sparks at the
  forge) and its empty-list painting, made from its real work, and Ahjo shows
  them. Each painting is made for the place it is shown (a tile, a row, a
  band), composed for that shape, never a crop that happens to fit. None of
  it ever delays anything. The world lives
  around the work, not on it: a picture under review sits on a quiet, neutral
  ground so its colours are judged true.
- **Emphasis is shaped, not striped.** To select or emphasise a thing, change
  the thing itself: its border or its background. Do not add a thin coloured
  bar at its edge.
- **Type has a hierarchy.** It has headers, group labels, numbers big enough
  to read at a glance, and comfortable body text. Take every type style from
  the theme's tokens (its shared values).
- **Reads everywhere.** Every page reads well on a laptop and on a wide
  desktop, at any zoom. Never cut off text that matters.

## The surfaces

**Swarm**

- **Sessions**: start an agent in the right folder in seconds. See and reach
  every session. Arrange sessions the way the user likes, and keep that
  arrangement. A session the user kills in Swarm leaves every window with
  it; one that ends on its own stays in its window as ended, so the user
  sees that it ended. On this page Ctrl+Shift+T opens a shell, with no
  form, beside the focused window in its session's folder, for running a command; while
  Files shows, the key reopens its closed tab, as a page's own keys win
  while it shows. From any other page the user stays where they are: a
  session clicked in the Sessions list or opened from a page's button shows
  in Peek over that page, and New, Ctrl+Shift+N and Ctrl+Shift+T open the
  start form or the shell there, the session started opening in Peek.
- **Files**: read and change what agents wrote, beside the session that wrote
  it. Editing works at least as well as in a good editor.
- **Harness**: what shapes an agent started in a folder: its instructions and
  where they come from, skills, hooks, settings and tools.
- **Saved agents**: each saved agent, where it is used, and its track record.
- **Issues**: what work is open across projects, and how it moves over time.
- **Relays**: a relay understood at a glance, with its steps, who does
  them, its gates and its loops. The page also shows the relay's comments and
  what has changed in it. A run shows on the same board, with a way to talk to
  the run's agents. A finished run reads back in full (desk AH56, AH57, AH60):
  - It opens on its timeline: the work, the waits, a shutdown and a resume
    each shown in time, explorable.
  - On the board, what went in and came out of each step are links that open
    beside the board.
  - A step shows what came in, the brief exactly as sent, and what it gave,
    side by side; everything in it is a link.
  - What the agent did is read from its own conversation: its words, with its
    actions folded under them, the raw conversation one click away.
  - A step's attempts sit side by side, outputs of the same name in a row,
    each attempt headed by why its gate failed or passed it. Ctrl+zoom sets
    how many fit across and holds from 2 outputs to 50; a click opens one
    large beside the critic's words about it
    (`/srv/data/ahjo-desk/evidence/ahjo-k8fg/design/mock/page.html`).
  - The Relays panel, beside any page, follows runs; Open on Relays goes
    deeper. An agent starts a run; the app has no Start.
- **Operations**: everything the machine does on its own, on one calendar: the
  prompts it sends and the host's timers, past and coming, each kind told by
  its shape and each state by its colour. Relay runs are not here: a relay is
  started on purpose, so its runs show on its board in Relays. It works like a
  calendar app: a prompt is made by pressing the time it should go, and
  anything shown opens in a popup beside it. What Operations is for
  and what good looks like: `areas/scheduled/README.md`.
- **Processes**: everything set up to run on this machine, by owner, with
  what changed, failed or restarted beside it; a unit is started, stopped
  or read from its row, and an event's card sends it to a session or
  reports it in Issues.
- **Machine**: how this machine is doing: its load over time by project,
  session and job, which work is waiting for room, and its software and
  disks. What the Host area behind both pages is for and what good looks
  like: `areas/host/README.md`.
- **Settings**: every setting, explained plainly and changed where it is shown.

**Desk**: an immersive review.

- Every open ask is in one list, in the order the user chooses. Each row
  carries its project's world, so the user never squints at a tag to know
  whose it is, and choosing an ask puts the whole Desk in its world at once:
  the whole window, its rail, list, answer, menus and fields, breathes with
  that project, not a few elements on the old Desk.
- Answered is where the user looks up what they decided (AH124): every
  ask that left Waiting, newest first under Today, Yesterday, This week and
  then each month, with Find over it. An ask stays there after its agent
  closes it; one withdrawn, dropped or closed unanswered is marked as such.
- The thing being asked about fills the screen. The answer column and the
  reply never move between asks: an ask with nothing to look at shows its
  world's painting where the pictures go. A smaller window drops that spare
  painting first, and the user can resize the columns.
- The user can store an answer and move on, and nobody hears of it. Stored
  answers stand in a group of their own under what waits, over all desks and
  out of its count. There the user sends several at once, or discusses them
  with one session as thinking, and they stay stored. One that cannot be
  sent stays and says why.
- When the Desk, not the user, chooses the ask in front (after Send, Drop
  or Undo), it shows where that ask came from (AH144). In 0.3 seconds the
  ask's row in the list opens into the middle, over a column that stays
  where it is; on Send, the answer is thrown to the foot of the list at the
  same time. With the list folded away, the answer goes under the left edge
  and the next ask comes out from under it. The words field and the reply
  belong to the new ask at once and take typing while it opens, and its
  pictures arrive as it lands. Text never shows through text. Moving between
  asks with J, K or a click still snaps, and reduced motion shows the end at
  once.
- The list scans in one face, JetBrains Mono, whatever the rows' worlds; the
  answer column wears its world's faces.
- An ask's pictures show one at a time with the rest on a strip under it,
  or all in one view, each as large as the room lets all of them be, with
  its caption; a click or Enter opens one and Escape goes back. The user
  switches between the two where the pictures are, not in Settings, and
  the choice is kept (AH88).
- Options are real made things to compare. Each option shows the asking
  agent's reason, when the agent gave one. The agent says how two options
  are best compared: side by side, swiped across one frame, or faded over
  each other; the user can switch.
- The user answers in their own words and with marks.
- A right click on anything opens what can be done to it, so the user says
  something about a spot without picking a tool first.
- A mark's words are written where the mark is: in a card beside it on a
  picture or clip, under the passage on a document, under a page. The answer
  only lists the marks; a click goes to one. The agent's reply to a mark
  sits at the mark too.
- Keep and lose need no words: they are the first things a right click on a
  picture offers, drawn where the user clicked.
- Everything the agent wrote can be selected and copied, and its links open.

**Brain**: a really good editor over what we know, and the place to write a
user's note.

- A user's note goes in with no extra steps, and agents file it later.
- Exploring the whole brain is a pleasure.

## When in doubt

Ask what the surface is for, and whether this thing serves that purpose. A
half-finished feature, or a number nobody acts on, makes the surface worse.
Remove it, and say that you removed it.
