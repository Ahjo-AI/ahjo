---
name: change-ahjo
description: Change Ahjo itself, in its repository at /srv/ahjo, and put the change on the user's machine. Use when adding or fixing an area, command, page or setting, upgrading the landmass node, or building the Windows app.
---

# Change Ahjo

`AGENTS.md`'s stop conditions (Stop before building) hold for every change.
Read what your kind of change needs, then build and check it as below.
`CODING_STANDARDS.md` is what the review will hold the change to; read the
rules your change touches before you build, not after the review:

| Change | Read |
|---|---|
| A page, or anything else on screen | `DESIGN.md` Principles and the surface it is on; `ARCHITECTURE.md` App pages and Kit, and the page crate's rustdoc; then See it on screen. A new page, panel or plugin page is designed before it is built: the shared `surface-design` skill (its brief, a mock first, the relay `design-a-surface`) |
| A page's behaviour: its store, pending choices, replies | `CODING_STANDARDS.md` State and Regression tests; the page crate's rustdoc |
| A command, contract or node area | `GLOSSARY.md`; `ARCHITECTURE.md` Rules the compiler holds, Node areas, Stored data and Errors; the area's node crate rustdoc |
| `kit/` | `ARCHITECTURE.md` Kit and Rules the compiler holds; tell the other owners when its interface changes |
| Install, upgrade or the Windows apps | `ARCHITECTURE.md` Install and upgrade and `bin/ahjo/src/install/mod.rs`, then [lead-and-deploy.md](lead-and-deploy.md) |
| Leading lanes, trying a commit on Windows, deploying by hand | [lead-and-deploy.md](lead-and-deploy.md) |

## Where a change lives

| Change | Place |
|---|---|
| An area's wire types: requests, events, errors | `areas/<area>/contract` |
| Node side: state, routes, commands (one definition is the CLI verb and the MCP tool), the area's `config.toml` section | `areas/<area>/node` |
| App side: store, views, the page's settings | `areas/<area>/app` |
| What every area plugs into | `kit/`; tell the other owners when you change its interface or a `contract` they use |
| Terminal engine, session holder, relay model and engine | `engine/` |
| A new area | its directory, plus one line in `bin/ahjo`'s `AREAS`, one in `bin/ahjo-swarm`'s `PAGES` and a dependency line in each `Cargo.toml` |
| `ahjo install`, `ahjo upgrade`, `ahjo uninstall` and `ahjo installed`, for Swarm and for each Desk and Brain instance | `bin/ahjo/src/install` |
| The binary's own words (`serve`, `help`, `version`), their help and the exit codes | `bin/ahjo/src/main.rs` |
| How every `ahjo <noun> <verb>` reads its arguments and prints its answer | `kit/node-kit/src/cli.rs` |
| What an agent is taught: every command is named in `skills/ahjo` (a test in `bin/ahjo` holds this) | `skills/ahjo` |

## Build and check

Work in a worktree of your own, not in `/srv/ahjo`, which other agents share:

```sh
git -C /srv/ahjo fetch origin
git -C /srv/ahjo worktree add /srv/ahjo-worktrees/<name> -b <name> origin/main
```

Choose checks for what can break.

- **Top-level prose only** (the files in `.github/workflows/ci.yml` under
  `paths-ignore`): read the result in context, verify claims, links and
  terminology, and run `git diff --check`. No application build or CI.
  Decisions about meaning still belong to Perttu.
- **Other changes**: exercise the affected behaviour. Check a script with
  representative inputs. For changes to the glossary, documentation with
  tested examples or skills, run the guards that read them.
- **Code**: run `skills/change-ahjo/check <crate>...` for the changed
  crates. For a shared Kit change include `--apps` before the crate names.
  This runs formatting, source guards, Clippy and the selected tests.
  Alternatively use branch CI. Mixed changes need all applicable checks.
  When a check catches a mistake, fix the cause and repeat what the fix
  could affect. Investigate flakes before trying again.

For individual builds and tests use `heavy run --memory <GiB> --` with
the environment from `check` (9 GiB for apps, 4 otherwise). For branch
CI run `cargo fmt --check`, push your branch and find the run with
`gh run list -R Ahjo-AI/ahjo --branch <name>`. Watch with
`gh run watch -R Ahjo-AI/ahjo <id> --exit-status --interval 60`.

## Land

Landing puts your commits on main and installs them on the user's machine.
First write in your commit messages, each on one line that starts with the word:

- `Note: <App or page>: <what the user can now do or see>` for each change the
  user will notice, such as `Note: Desk: an answer whose session is gone offers
  to start one`. These lines are the version's notes. They are public: no
  private project's content, no prompts and nothing about the user.
- `By-hand: <why>` when stored data converts, a setting must change first or
  the version of Host's ledger changes. Nothing is installed until the lead
  does it.

When the relevant checks pass:

```sh
git fetch origin && git rebase origin/main && skills/change-ahjo/land
```

`land` pushes, starts the install and returns. The install waits for other
deploys and for running relay runs. Sessions live on. You get a message only
when something failed or waits for the lead: find the cause and land a fix, or pass a
`By-hand` message to the lead.

For changes that trigger CI, check the run (`gh run list -R Ahjo-AI/ahjo`).
Afterwards remove what you made:
`git -C /srv/ahjo worktree remove /srv/ahjo-worktrees/<name>` and
`git -C /srv/ahjo branch -d <name>`. If you pushed the branch to GitHub,
delete it there once your change is on main, even if the rebase gave the
commit a new hash: `git -C /srv/ahjo push origin --delete <name>`.

## See it on screen

Run the app against a node of your own on a private display, then look at the
screenshot. `skills/change-ahjo/try-linux` starts both, with Swarm on them, on
a port and display no other agent has, and keeps the user's files, settings
and sessions out of them:

1. Build both binaries:
   `heavy run --memory 9 -- cargo build -p ahjo -p ahjo-app-swarm`.
2. Start them: `skills/change-ahjo/try-linux`. It prints `S` (the scratch
   folder, with the logs and the terminals' `tmux.sock`), `NODE` and `D` (the
   display); set these in your shell. `--config` adds a table to the node's
   `config.toml`, `--size` sets the display. They run on after your command
   ends.
3. Open the page with `$B/ahjo view open <page> --node $NODE`, where
   `B=${CARGO_TARGET_DIR:-$PWD/target}/debug` (every `ahjo` call names your
   node with `--node`, or it reaches the user's), and take
   `ffmpeg -f x11grab -i $D -frames:v 1 $S/shot.png`.
   Use it as a person does with `xdotool` on your display: `DISPLAY=$D
   xdotool mousemove <x> <y> click 1`, `xdotool key Down Return Escape
   ctrl+p`, `xdotool type --delay 20 'text'`. Coordinates are the
   screenshot's pixels; give the app a moment after each action before the
   next screenshot. Walk a journey this way, not by opening pages alone:
   clicks, keys and typing are what show focus, order and dead ends.
4. Stop what you started: `skills/change-ahjo/try-linux stop $S`. The
   folder's files stay.
5. Before you land, run your commit's Windows apps and look at every
   screenshot: [lead-and-deploy.md](lead-and-deploy.md), Try it on Windows.
