# The panel has tabs and parts, and several are kept by name

Everything a page opens beside another page stands in the window's one
column for it, the panel, which the shell owns (`Host::show_panel`,
`kit/app-kit/src/panel.rs`). The user chose how it works on desk ask AH204
(2026-12-23):

- "A panel has tabs, and each tab is one thing: an issue, a file, the issue
  list."
- A panel splits into parts, one above another, while there is room.
- The names of the user's panels stand at the top right of the window. A
  press on a name shows that panel, and another hides it. "It comes back with
  its tabs, its parts and their heights as you left them, also after a
  restart."
- "One panel shows at a time, and its parts stand one above another, never
  side by side. To see two things together, you put them in the same panel."
- All panels share one width, so changing between them resizes no terminal.
  A step opened from a run keeps its own wider width.
- An issue or a file that was only clicked has its name in italics and is
  replaced by the next one clicked, until it is kept: by a double click on
  its tab, "Keep open" in the tab's menu, or being written on.
- Send, and a relay's card, stand in a part of their own without tabs, under
  what they were started from, and go when they are done. In a window too low
  for both, the one asked for last shows.

This replaces ADR 0001, where the panel showed one content at a time and Back
brought back the content it opened over. What still holds from it: the shell
owns the one place for things opened beside a page. Surfaces that pages owned
themselves had each grown their own look, keys, layout and dismissal, and
duplicated features such as Files beside the Files page.

Tabs came first (ahjo-blmw.1), then Send and a relay's card under them
(ahjo-blmw.5) and a tab for each issue (ahjo-blmw.2). A tab for each file,
parts, named panels and coming back after a restart are built by the other
Beads under ahjo-blmw; until each is closed, Files has one tab for all it
opens, and the panel has one part and no name.

## Considered options

- **One content at a time, with Back** (ADR 0001). It could not keep an issue
  and the file it names within reach of each other.
- **Panels side by side.** Each takes its width from the terminals.
- **A width for each panel.** Changing between two panels would resize every
  terminal, on the phone too.
- **A new tab for every file clicked.** Reading through a few files would
  fill the panel with tabs.

## Consequences

- Hiding the panel loses nothing and asks nothing; closing a tab asks when it
  holds unsaved work. Content there for one act, such as Send, closes when it
  is done.
- Back in the panel's head is only for steps taken from what a tab shows, such
  as from a brain page to the list it was found in, or from an issue to the
  one that named it.
- Layers over the page (Overview, Peek, a rename in place) are a separate
  thing. Peek stays over the page because it is a glance.
- The shell's left column, where pages lend side sections
  (`Host::lend_side`), is a separate thing too.
