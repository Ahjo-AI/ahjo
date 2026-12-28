# Ahjo

Ahjo is three apps on one app kit. Ahjo Swarm is the user's agent
workspace: terminals, files, work, host and relays in one Rust binary, used
through a native app and the `ahjo` CLI, which also reaches the brain. Ahjo
Brain and Ahjo Desk are standalone apps. `VISION.md` says what Swarm is for,
`DESIGN.md` what good looks like in the app, `ARCHITECTURE.md` how it is built
(its boundaries and Kit), `GLOSSARY.md` what its words mean and `CODING_STANDARDS.md` what a review holds a
change to. Before editing Ahjo, read `skills/change-ahjo/SKILL.md` and create your own
worktree as it describes. Leave the shared checkout for integration.

## The user works on this machine while you do

- The user's tmux sessions survive everything you do. Tests start their own
  tmux servers and Ahjo nodes through `kit/testkit` and act only on those,
  never on the real fleet or the real Tailscale. A test needs only Rust and
  tmux: any other program (`bd`, `gh`, a harness) is a fake the test writes.
- Other agents run at the same time. Pick unique scratch names and ports.
- Build and test through `heavy run --memory <GiB>`.

## Stop before building

Stop and bring it to whoever leads the work before you build when the change:

- crosses a boundary `ARCHITECTURE.md` lists;
- needs an interaction shape no kit element has (`ARCHITECTURE.md`, Kit).
  Extending an element that has the shape is ordinary work in `kit/`;
- is hard to undo: it loses or rewrites stored data that cannot be rebuilt,
  changes a contract that other programs or nodes rely on, or changes what
  other clients of a shared tmux session see.

That something is written down does not stop the work by itself: weigh
what changing it costs (`/home/perttu/AGENTS.md`, Decisions). A small
change to how something looks or reads, within `DESIGN.md`'s intent and easy
to undo, is the lead's to decide, with review. The lead brings the user a
change to what `VISION.md`, `DESIGN.md`, `ARCHITECTURE.md`, `SECURITY.md`,
`GLOSSARY.md`, this file, `CODING_STANDARDS.md` or a skill means. Lowering a size threshold
within its stated purpose goes ahead with review; changing which session Send
reaches, or who can reach a node, goes to the user.

## Owning a piece

You own an outcome, such as a page being good on its journeys, and keep going
until it is. Fix what the assigned outcome requires, wherever the cause lives. Land it
(`skills/change-ahjo/SKILL.md`, Land) when the change passes the checks; CI runs the whole workspace on main too, and a
red main is fixed forward by whoever broke it. Tell the other owners only when
you change a `contract` or `kit/` interface they use. The `beads` skill says which
findings become a Bead.

When the user corrects the work or states a preference in your session rather
than on the desk, carry it to the brain page it corrects before the task ends
(`brain-update`, "When Perttu corrects you in a session"); nothing else will.
Lessons that would help work outside Ahjo go to the brain too.

For anything on screen, run the app against a node of your own on a private
display and look at the screenshot. A passing test does not show that a page
is good.

## Checks

Before landing, one full set of checks passes: GitHub's CI on your
branch, or the local checklist, source guards included even for a single-crate
change (`skills/change-ahjo/SKILL.md`, Build and check).
Write a test for behaviour that could break again, not for how something looks.
A red CI run is never rerun to green: chase a flake by reading the code and
making the test deterministic, whoever's change it surfaced on.
