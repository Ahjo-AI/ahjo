# Architecture

This file says how Ahjo is built: its crates, the boundaries between them,
and the kit every app is made from. Read it before you decide where a change
goes. It holds what lasts. How one module works is in that module's rustdoc;
what the user sees and why is in `DESIGN.md`; a trade-off that is hard to
undo is in `docs/adr/`; the trust model is in `SECURITY.md`.

## Why this shape

Many agents work on Ahjo at the same time. The shape serves them in three
ways:

- One piece of work stays inside one directory.
- A build covers only the area being changed.
- The boundaries are not a convention: the build and the source guards in
  `bin/ahjo/tests` refuse code that breaks them (Rules the compiler holds).

## Apps and the node

This repository holds three products and the software they share
([ADR 0010](docs/adr/0010-one-repository-for-three-apps.md)). Keep the
three apart:

- **Products.** Ahjo Swarm (`ahjo`, the node and command line, and
  `ahjo-swarm`, the native app), Ahjo Brain (its server, command and app)
  and Ahjo Desk (its server, command, browser desk and app). Each installs
  and runs without the other two. Together they connect only through each
  other's public interfaces.
- **Shared software.** The app kit, the node kit, the contracts, the engine
  crates, and the install and release. The products use them; no product
  owns them.
- **User data.** A brain's pages, a desk's asks and answers, Beads stores and
  the configuration. They belong to the user and live outside the
  installation. Upgrades never lose them, or change their format without a
  way back. Ahjo writes each only through the product that owns its format.

These boundaries hold across them:

- **Any mix, on any machine.** A machine may run any combination of Swarm,
  Desk and Brain, or use them entirely from another machine. A workspace's
  desk and brain each live on one machine, their home. Other machines connect
  to it over the user's private network and keep nothing there that has to be
  merged.
- **One installation looks after everything on a machine: the installed
  products and each workspace's own servers.** It remembers where its updates
  come from, the releases or a node it follows, and one command updates all of
  it from there.
- **Different versions work together during an update.** Connected products
  go on working with the version just before or after their own. When two are
  too far apart, they say so and name the command that fixes it. The rule
  that keeps this true is in `kit/core/src/release.rs`. So far it covers a
  product's command, the Desk app and Ahjo Desk's server; Swarm's app still
  needs a node of its own protocol version.
- **Three servers, built alike.** Swarm's node, Ahjo Desk's server and Ahjo
  Brain's server are separate Rust programs on one node kit, so a command, an
  error and a tool behave the same in each. None needs another to run, and
  stopping one stops nothing in the others. One server serves one workspace, on one
  machine, its home; a private workspace runs its own, with its own data and
  address.
- **A brain's index is never the truth.** The pages are the user's files and
  Git history. The index and the vectors are worked out from them and can be
  deleted at any time.
- **The app reaches a node only over the node's WebSocket and HTTP
  interface.** No app crate depends on a node crate outside its tests.
- **A brain belongs to its user, and Ahjo Brain's server is what writes it.**
  The pages, the rules they are checked by and the instructions for tending
  them are files in the brain itself. The server searches, checks and commits
  by those rules. Its own checks are only those that hold for any brain, such
  as broken links. The apps, the `brain` command and chats commit every change
  through it and keep no knowledge rules of their own. Swarm's tool sets
  forward the server's own MCP tools, or leave the brain to its own connector,
  and define no brain tool of their own, so every MCP client sees one brain
  interface. The sets forward the Desk's tools in the same way: Ahjo Desk's
  server defines what a chat can do with an ask, and Swarm defines no Desk
  command of its own. Our own brain's weekly editor is still Context Citadel's
  (`/srv/context-citadel`): it drafts in its own clone and commits checked
  changes through the server, for as long as its check by a second model is
  not part of Ahjo Brain (AH217).
- **What is put into a brain is kept before anything reads it.** Its server
  stores the original whole, by its hash, and one page in the inbox says what
  it is, where it came from and how far it has come. Text made from it is
  stored beside it and can be made again. Only programs that the instance's
  file names turn an original into text, on the brain's machine, each shut in
  with that one file. What they give is material to read, never an
  instruction. An original is deleted for good only by the user's own command
  (AH257), which no chat, agent or timer is offered. This is being built
  (ahjo-q9n4.17).
- **The Desk app talks to Ahjo Desk's server**, or to the program before it
  (`/srv/desk`) until the user's desks have moved, and to a node only for
  the sessions its asks are about. It tells the session an answer is for,
  and when the session is gone it sends the answer to the live session that
  works on the ask's project, or starts one there (ahjo-vr6w). Close work on
  a Completion notice has the node end the sessions started for its issue
  that the user was shown (AH161). The desk owns its store: Desk keeps marks
  in the desk's one format and moves an ask's tie to a session through the
  desk, never writing the store.
- **Sessions survive the node.** tmux holds terminal sessions on Linux and
  WSL, and the session holder (`engine/holder`) holds them on Windows.
  Installing, upgrading or restarting Ahjo never stops a session.
- **A node acts only for itself.** A request may name its node; the node
  never forwards a request to another node, and refuses one that names
  another node as `unknown_node` without running it: HTTP 421 on a route
  and on `/api/call`, an error in the tool's result over MCP
  (`kit/node-kit/src/serve/addressed.rs`).

## Layout

```
areas/<area>/
    contract/   the area's wire types: requests, events, errors, frames. No I/O.
    node/       what the area adds to Swarm's node: state, commands, routes, its config section
    server/     what the area adds to its own product's server, for Ahjo Desk and Ahjo Brain
    app/        the app side: store, views, its page
kit/
    core/       ids, the error shape, the frame envelope, the node's own frames
    document/   a Markdown text read into what a page shows, for the app kit and the brain's engine. No I/O.
    node-kit/   what a node area plugs into
    app-kit/    what an app area plugs into: theme, widgets, node link, Host, Page
    app-shell/  Swarm's shell: window chrome, tab bar, keys, view control
    testkit/    starts a node holding only the areas a test names
bin/
    ahjo/        the node and CLI: its list of areas, install and upgrade
    ahjo-swarm/  Swarm's native app: the shell and its list of pages
    ahjo-brain/  Ahjo Brain
    ahjo-desk/   Ahjo Desk
    desk/        Ahjo Desk's server and the `desk` command
    brain/       Ahjo Brain's server and the `brain` command
engine/         terminal engine, session holder, issue references, relay model and engine,
                an ask's model and the desk's records, the brain's pages, Host's
                decision on what may start
vendor/         patched upstream crates (`Cargo.toml`, `[patch.crates-io]`)
```

Each directory under an area, `kit/`, `bin/` and `engine/` is one crate. The
areas are listed in `bin/ahjo`'s `AREAS`, and Swarm's pages in
`bin/ahjo-swarm`'s `PAGES`.

## Rules the compiler holds

Code that breaks one of these rules fails the build or the source guards in
`bin/ahjo/tests` (`layout.rs`, `areas.rs`), which run in CI. The compiler
holds the contracts; the guards hold the layout and the dependency rules.

1. **One contract per area.** Both sides of an area use the same `contract`
   crate, and so does a standalone app that uses the area's data. When a
   field changes, every caller fails to build.
2. **Areas register themselves.**
   - A node area gives `node-kit` its commands, its client actions and the
     few routes the one API allows (One API). One command definition is the
     CLI verb, the MCP tool and the app's call.
   - An app area gives `app-kit` its page. The page declares its frame kinds,
     channels, the asks it answers and its chords.
   - The binaries hold only the lists.

   So a change inside an area touches only that area's directory. A new
   area adds a line to `AREAS`, one to `PAGES` if it has a page, and the
   matching dependency line in each binary's `Cargo.toml`.
3. **Dependencies point one way.**
   - `contract` depends on `core` and on three crates in `engine/`: `issue-ref`
     (an issue's reference, plain data), `relay-model` (the relays' wire
     data) and `desk-model` (an ask as it reads). A node, a server or an app
     reaches those three only through a contract that re-exports them.
   - `node` depends on its own `contract` and on `node-kit`.
   - `app` depends on its own `contract` and on `app-kit`.
   - `server` depends on its own `contract`, on `node-kit` and on `engine/`
     crates, never on another area's `node`, `app` or `server`.
   - An area that needs another area uses that area's `contract` or an
     interface it provides (Provided interfaces), never its `node` or `app`
     crate. Tests may.
   - Standalone apps under `bin/` may use `app-kit` and area contracts.
   - `kit/` and `engine/` use no area.
   - Node and server crates never depend on the GUI toolkit (`gpui`, `gpui-pre`,
     `gpui-pre-platform`). App crates never depend on the web server
     (`axum`). Contracts depend on neither. These bans hold on every target
     and under any rename; tests of these crates may still use them.

   `bin/ahjo/tests/layout.rs` enforces this rule.

## Node areas

A node area is a `Listing` in `AREAS` and a build function that returns an
`Area` (`kit/node-kit/src/area.rs`). `node-kit` refuses listings that clash
before it builds any area. Each area's node crate says at its top what the
area does and describes its section of `config.toml`; an area reads only its
own section, and the node refuses to start on a section no area reads.

### One API

Everything that acts on an area, from the app, the command line, MCP or a
tool set, runs one of the area's commands.

- `POST /api/call/<command>` and MCP's `tools/call` run the same handler. An
  area runs another area's command through the same call
  (`kit/node-kit/src/mcp/calls.rs`), never by reaching into its state.
- A command's name, request and response come from one type in the area's
  contract, so a field changed on one side fails the build on the other.
- Each command declares its effect: reads, writes, sets or destroys. A
  command that only reads is marked as a read. `bin/ahjo/tests/effects.txt`
  is the reviewed list.
- **Commands, not routes.** An area serves HTTP routes of its own only for
  what a command cannot carry: bytes (file contents, drops) and hooks an
  outside program posts to. A page that needs something new from the node
  gets a command, never a route.
- **`/ws` carries what streams**: what the node pushes, and a terminal's keys
  and screen. An action the user takes is a command.

### Provided interfaces

When one area offers something to other areas, it offers a narrow trait.
This is the one sanctioned coupling between areas besides contracts.

- The trait lives in the provider's contract or engine crate, never in
  `node-kit`.
- The provider fills it while it is built; a reader reads it after every
  area is built, so the order of `AREAS` never matters.
- The node refuses an interface filled twice.

`Sessions` (`engine/term/src/sessions.rs`) and `Resolver`
(`areas/issue/contract/src/resolver.rs`) are the two today.

## App pages

A page is a build function in `PAGES` that returns an entity implementing
`app-kit`'s `Page` (`kit/app-kit/src/page.rs`). Each page crate says at its
top what the page does.

- **The shell owns the window**: the tab bar, the dismissal stack, the keys
  panel, the status line and the node connection. A page owns its content.
- **Host, Hub and AppFrame.** The `Hub` is the state the shell and every page
  share. The `AppFrame` is the part with no node behind it: the stack of
  popups, menus and layers, the status line and the toast. A `Host` is a
  page's handle on the `Hub`. Ahjo Brain and Ahjo Desk each hold an
  `AppFrame` of their own and no `Hub`, so a gesture behaves the same in all
  three apps. A standalone app uses its own Escape for its own modes only
  when the frame's stack is empty.
- **Pages never depend on each other.** A page sends an `Ask`, plain data
  that goes to the page declaring it answers that ask
  (`kit/app-kit/src/ask.rs`).
  What one page knows and others show is a read model, a plain type in its
  area's contract with one publisher.

## Stored data

A stored file's schema number changes when a field is renamed or a field's
meaning changes, together with an upgrade that moves older files on. An added
optional field leaves the number as it is. The relays' upgrade
(`engine/relays/src/state_upgrade.rs`) is the example to follow.

Host's records, the machine measurements its meter
(`areas/host/node/src/meter`) appends while `[host] records` is set, are
defined in `areas/host/contract/src/record.rs`, with their version and file
layout. `/srv`'s heavy and gpu-lock append what they were asked and answered
to the same folder, as `areas/host/contract/src/claims.rs` defines it.

Ahjo Brain's server keeps `signs.json` in its own folder: the signs that a
page may be wrong which somebody has judged, with who and when. Losing it only
brings those signs back.

**Host's claims need no node.** `ahjo host run` and `ahjo host change` decide
by themselves, through `engine/admission`, under a lock on one state file that
they and the node's Host area write through the same crate. They are the
binary's own verbs, for the command line only. No process is in charge, so
stopping the node stops no job and no request. A state file that is missing or
broken refuses every request and is never taken for an empty machine;
`ahjo host repair` makes it again, only when asked, from the jobs' scopes that
are alive and the record, and keeps the broken one.

**Host is in charge where its state folder has `settings.toml`.** heavy and
gpu-lock are to look for that one file. `ahjo host create --settings` puts it
there after the ledger, and `ahjo host close` takes it away after the ledger,
and only while nothing runs, waits or is reserved. So nobody gives out room
that Host gives out too, whatever moment either is stopped at.

**What was said is added, never rewritten.** The desk keeps its records in
one database file that only its server opens. Rounds, answers, marks and
comments are insert-only, and the database refuses to change them. What is
worked out from them, such as whether an ask is open, is never stored as a
second truth.

## Errors

Every error has one shape, defined in `core`: a stable `code` and a `message`
for people. Each area owns its codes in its `contract`. Every command handler
and area route answers an error in that shape, never a bare string, and the
app and the command line read it. (A few transport refusals before any
handler runs, such as a message too large, are plain HTTP.) The command
line's exit codes are in `ahjo --help`.

## Install and upgrade

`ahjo install`, `ahjo upgrade`, `ahjo uninstall` and `ahjo installed` are
the binary's own verbs, not commands of an area, and have no MCP tool
(`bin/ahjo/src/install/mod.rs` says why). They set up Swarm's node and each
instance of Ahjo Desk and Ahjo Brain, and `ahjo install` is the only writer
of an instance's file (`bin/ahjo/src/install/product.rs`). The steps are in
`skills/change-ahjo/lead-and-deploy.md`.

Each release puts Ahjo's Linux programs in one signed download on GitHub.
Installing checks the download against the release's checksums; upgrading
refuses a file whose signature does not match. Windows apps are not
published. They are built on Windows, and a node serves the builds of its own
commit to the user's other machines, which so stay in step with it. A Linux
machine that follows the node updates from it by itself
(`bin/ahjo/src/install/follow.rs`).

An upgrade that is stopped ends whole, on the old builds or the new. It
answers a stop it can hear itself. For one it cannot, such as the machine
going down, it keeps a journal in the config folder, and the next install,
upgrade or uninstall first puts right what it left
(`bin/ahjo/src/install/halfway.rs`).

## Kit

**Every interaction has one element in the kit, the same in Swarm, Brain and
Desk.** Build with the kit's element. When an element falls short, extend it
in `kit/`. How each element behaves is in its module's rustdoc.

Paths are under `kit/app-kit/src` (`ahjo_app_kit`). `kit::` means
`widgets::kit`, and `pane::` means `widgets::pane`.

| Element | Use it for | Where |
| --- | --- | --- |
| Popup | anything small opened over the page, against what it came from: under it, or beside it on its left for a card from a column's entry | `popup`, `Host::popup`, `popup::Spot`, `Spot::to_left` |
| Popup opener | what a popup opens from, giving its bounds so the popup stands flush against it | `popup::OpensPopup`, `popup::OpensPopupOnClick`, `popup::Opener`, `popup::to_page` |
| Form in a popup | a small form whose fields scroll and whose actions stay in view | `popup::form`, `popup::drawn` |
| Details card | a thing's details and acts in a popup beside it | `popup::card`, `popup::CardAct` |
| Menu | a list of acts with keys, rules, refused rows and submenus | `Host::menu_on`, `menu_from`, `menu_keyed`, `menu_armed`; `menu::MenuRow` |
| Confirm | a dangerous act asked about before it runs: one armed row | `Host::confirm` |
| Layer | a surface across the page or window, such as Overview or Peek; one shown as a card may close on a press outside it, anywhere in the window | `Host::layer`, `frame::Layer`, `frame::Shape`, `Layer::closes_outside` |
| Close control | the one small × on every surface that opens, except a menu, a confirm, an edit in place and a toast; `kit::cross` for removing something | `kit::close`, `kit::cross` |
| Escape and the stack | Escape closes only the top popup, menu or layer; a layer that keeps Escape for its content does not close on it (Peek closes on Shift+Escape), and a popup may refuse to close. A popup that asks for a shortcut's new keys hears every other key before any shortcut does | `frame::key`, `frame::dismiss_top`, `Layer::keeps_escape`, `Popup::may_close`, `Popup::takes_keys` |
| Panel | content opened beside the page, each in a tab; it stays while the user works on the page, unless it is about one thing there and closes on a click outside it, or is there for one act (`Panel::passing`), stands under the tabs without one and closes when that is done | `Host::show_panel`, `panel::Panel`, `panel::PanelView`, `PanelView::clicked_outside` |
| Tabs | which tabs a row has, their order, the one shown before, and one that the next opened replaces | `tabs::Tabs` |
| Edge column | a column at the window's edge in an app without the shell | `panel::EdgeColumn` |
| Side section | a page's part of the shell's left column | `Host::lend_side`, `SideOn` |
| Drag | the pointer held from a press until it is let go | `widgets::drag::Held`, `drag::held` |
| Grip | an edge dragged to size what it edges | `kit::grip` |
| Scroll area | content that scrolls down, across or both | `pane::scroll`, `pane::scroll_x`, `pane::scroll_both`, `pane::scroll_thumb` |
| Long list | a scrolling list of rows of equal height | `pane::long_list` |
| List cursor | the keyboard cursor of a list or a grid | `widgets::cursor::step`, `cursor::Step`, `cursor::page_rows`, `cursor::page_in`, `cursor::grid` |
| Pick list | a list whose rows are taken by a click or Enter | `widgets::pick::Highlight`, `pick::Rows`, `pick::Pick`, `pane::pick_row` |
| Calendar | timed things on a week of days and hours | `widgets::calendar::Calendar`, `calendar::Frame`, `calendar::Item`, `calendar::Moving`, `calendar::Dropped`, `calendar::OnSlot`, `calendar::OnMenu` |
| Charts | a measure over time on a fixed scale, its kinds stacked in the theme's series colours; days of hours as squares by level on the theme's grey ramp, hatched when off and dotted when not recorded, with problem and restart marks; a legend whose kinds open their split on hover; the squares' key, behind a small (i) where room is short; a time stack's hours can be pointed at and pressed | `widgets::chart::time_stack`, `chart::hour_grid`, `chart::legend`, `chart::split`, `chart::key`, `chart::info`, `chart::Level`, `chart::Shade`, `Theme::series`, `Theme::ramp`; `Popup::on_origin_click` for a press under a hover popup |
| Range of days | days chosen on a strip of days: a drag across it, an edge dragged, a click for one day, an arrow key for an end | `widgets::day_range::follow`, `day_range::Strip`, `day_range::Range`, `day_range::paint_wash`, `day_range::paint_edges` |
| Dial | how much of a whole is used now, as a lit arc with its figure, whole or in two parts with their key, or a bare ring | `widgets::dial::dial`, `dial::split`, `dial::split_key`, `dial::ring` |
| Tiles | things of one kind shown side by side or one under another, such as runs; the one that waits on the user edged | `pane::tile`, `pane::grid`, `pane::columns` (balanced columns of cards) |
| Page skeleton | a list beside the thing, with heads, rows, tables, empty states and Send | `pane::page`, `list`, `detail`, `detail_wide_scrolled`, `row`, `table`, `empty`, `send` |
| Text field | any typed text, one line or a wrapping note, with undo and an edit menu | `widgets::field::TextField`, `widgets::undo`, `frame::of` |
| Code | a file's text: line numbers, syntax colours, find, edits | `widgets::code::Code` |
| Comment | the field a comment is written in, with Discard and what adds it | `widgets::comment::comment`, `comment::text`, `comment::Keys` |
| Rename in place | a name renamed where it is shown | `widgets::inline_edit::InlineEdit` |
| Merge | a text somebody else changed under an unsaved edit: what changed shown in it, a side picked where both changed it, as code or as prose | `widgets::merge::Merge`, `merge::choices`, `merge::code_row`, `merge::prose`, `merge::rows` |
| Fitted name | a name in a row too narrow for it at times | `widgets::fit::words`, `fit::fit` |
| Search | every filter of a list | `text::fuzzy::filter`, `fuzzy::matches` |
| Paths in prose | a path written in text, offered as a link that opens it in Files | `text::paths::find`, `kit::linked_text` |
| Finder | picking one or several things from a list by typing | `widgets::finder::Finder` |
| Notices | the status line and the toast | `Host::report`, `Host::toast`, `frame::over_page`, `frame::over_window`, `frame::notices`, `frame::notices_in` |
| Settings file | an app's JSON settings | `settings_file::SettingsFile`, `KeepsSettings` |
| Page settings | a setting shown on Swarm's Settings page | `Page::SETTINGS`, `declared::Setting` |
| Unsaved work | a view holding edits not yet kept, asked about when the window closes | `Host::guard_close` |
| Theme picker | choosing the theme, in every app | `widgets::theme_picker::button`, `open` |
| Tip | an explanation shown on hover: at the pointer, or beside a row it must not cover | `kit::tip`, `kit::side_tip` |
| Buttons and toggles | an act, a chosen option, a switch, an act in a head, a link in text | `kit::button`, `kit::option`, `kit::toggle`, `pane::act`, `kit::link`, `kit::linked_text` |
| Decision in place | a question with its acts beside it, or under it where there is no room | `pane::asks` |
| Folded text | what shows the rest of a text cut short, or cuts it again | `kit::fold` |
| Folding head actions | a head's actions that fold into its "…" menu when there is no room | `pane::folding`, `pane::Fold` |
| Tabs | a bar of tabs with the shown tab marked | `kit::tab_bar`, `kit::tab`, `kit::tab_label` |
| Dragged file | a file on a node, dragged from one page onto another | `drag::NodeFile` |
| File picking | the desktop's file picker or save dialog, or a typed path where there is none | `widgets::path_picker::pick`, `pick_folder`, `save` (over a page's host or an app's own frame: `Over`) |
| Document | a page's Markdown read as a page: only what shows is built, a selection crosses blocks and copies their Markdown, and every drawn letter knows its bytes in the text. The page gives the text, its look and what its links mean | `widgets::document::Document`, `Page`, `Look`, `document::read` |
| Markdown | prose drawn in the theme | `widgets::markdown` |
| Selectable text | prose that can be selected and copied | `widgets::select::Selectable`, `widgets::select::padded` (start a selection in card padding) |
| Tokens | every colour, size, corner, type size and motion | `theme` (`size`, `ty`, `board`, `fade`, `motion`), and a page's own tokens beside the page |
| Web view | a web page inside the window, on Windows | `web_view::WebSurface`, `WebViewSetup`, `Scheme` |
| Window evidence | what a report attaches: pixels, pins and the app's state | `Host::capture`, `Host::capture_screen`, `Host::window_state` |
| Pin layer | choosing what of the screen a report sends, by marking it on a frozen picture | `pin_layer::open`, `PinLayer::set_report`, `PinLayer::sends`, `Sends`, `PinLayerEvent`, `pin_layer::close` |
| Own window | content in its own window, with the kit frame | `own_window::open` |
| App zoom | the whole app's size, the window's own scale | `zoom::app` |
| Shortcuts | which keys run which action: a page declares a chord with its name, group and default keys, and the user's `keys.toml` beside `app.json` changes a group or one action. What runs a key and every hint of it read the same map, so a hint is never written by hand | `chords::Chord`, `keymap`, `keys_file::keys`, `keys_file::hint`, `MenuRow::runs_on`, `zoom::from_key` |
| AppFrame and Hub | a window's stack and notices with no node; Swarm's shared state (App pages) | `frame::AppFrame`, `hub::Hub` |

`bin/ahjo/tests/layout.rs` refuses selected hand-made patterns outside the
kit (a page's own scroll area, a popup placed by hand, a press outside caught
by hand, a page's own close button, a literal size or colour) and names the
element to use. It does not catch every element. Its list of allowed
exceptions, each with its reason, only shrinks.

## Trust

Who and what a node trusts, and where its guards stand, is in `SECURITY.md`.

## Words

The words and what they mean are in `GLOSSARY.md`, which builds on
`/srv/GLOSSARY.md`. New code, schema fields and command names use only
glossary words. `bin/ahjo/tests/words` keeps the words under _Avoid_ out of
the docs, skills, help, tool descriptions and app strings.
