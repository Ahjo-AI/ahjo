# A plugin is an outside program's page in the panel

A plugin is an outside program that `config.toml` names in `[plugins]` with
the address of a page it serves. Swarm shows that page in a tab of the
panel (ADR 0011), loaded from the program's own address, and tells it two
facts: the session in focus and the theme. Ahjo never starts or watches the
program, and the page gets no way to call Ahjo through the panel; the program
uses the `ahjo` command line as any program on the machine does. The plugins
area (`areas/plugins`) holds the point; the page's side of the contract is in
`areas/plugins/app/src/fact.rs` and `look.rs`.

We chose this because another project (Totem) needed a page beside the
terminals that knows the session in focus, and nothing project-specific may
be built into Swarm. A page and two facts meet that need with one general
area.

## Considered options

- **An extension API** with deeper integration (marks on sessions, menu
  entries, a plugin's commands as MCP tools). Rejected for now: each is a
  contract other programs will lean on, so it waits for a second plugin that
  needs it.
- **A page of its own in the window's top row.** Each there is one of Swarm's
  own purposes; a plugin is used while working in a terminal, which is what the panel is for.
- **The app's own scheme**, as Files' web pages use (ADR 0006). A plugin's
  page needs its program's origin to call it.

## Consequences

- The theme is told because a page that guesses the five meaning colours
  breaks the one rule colour has (`DESIGN.md`). Its names are the theme's own
  token names, so a token renamed in the kit is renamed here.
- The page brings one thing back: its icon, for the panel's head. It is the
  icon the page links for a browser, or its program's `/icon.svg`, handed
  over as one small PNG (`areas/plugins/app/src/icon.rs`), so a plugin needs
  no setting for it and the page gets no way to call Ahjo.
- On Linux the page opens in the browser, is told neither fact and brings no
  icon.
- When nothing accepts a connection at a plugin's address, the panel says so
  with the address.
