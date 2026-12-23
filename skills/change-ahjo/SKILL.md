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
| Leading lanes, trying a batch on Windows, deploying | [lead-and-deploy.md](lead-and-deploy.md) |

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

Before a change goes to main it passes one full set of checks. Choose either
(AH184):

- **CI on your branch** takes 10 to 15 minutes and uses no `heavy` slot on
  this machine. Run `cargo fmt --check`, commit, then:

  ```sh
  git push -u origin <name>
  gh run list -R Ahjo-AI/ahjo --branch <name> --commit "$(git rev-parse HEAD)"
  gh run watch -R Ahjo-AI/ahjo <run id> --exit-status --interval 60
  ```

  If the list is empty, wait 10 seconds and run it again. Run the watch as a
  background job, since it can outlast your tool's time limit. The checks pass
  when that run is green.
  All agents here share GitHub's 5,000 requests an hour, so any loop of yours
  that asks GitHub waits at least 60 seconds between requests.
- **The local checks** below, quicker for a small crate when `heavy status`
  shows a free slot.

Run the local checks one build at a time, through `heavy`. `<GiB>` is 9 when
the build includes an app crate (named `ahjo-app*` or `ahjo-*-app`; `heavy`
has killed those at 7.5), and 4 for the rest. `tmux`
on `PATH` here is a wrapper that refuses `kill-server`, so give the tests the
real one, and the app crates the system `pkg-config`. The last line runs the
guards in `bin/ahjo/tests` (`layout.rs`: dependencies, kit interactions,
literal sizes; `areas.rs`: command names, the `ahjo` skill, and the
glossaries' _Avoid_ words in docs, skills, help, tool descriptions and app
strings; `mcp_quality.rs`: what the MCP costs an agent to carry, and whether
a search in its own words finds the right tool; `mcp.rs`: what connected
apps such as ChatGPT can reach), which a page or area crate's own tests
never run:

```sh
export AHJO_REQUIRE_TMUX=1 AHJO_TMUX=/home/linuxbrew/.linuxbrew/bin/tmux PKG_CONFIG=/usr/bin/pkg-config
cargo fmt --check
heavy run --memory <GiB> -- cargo clippy -p <crate> --all-targets -- -D warnings
heavy run --memory <GiB> -- cargo nextest run -p <crate>
heavy run --memory 4 -- cargo nextest run -p ahjo --test layout --test areas --test mcp_quality --test mcp
```

Make style edits before the checks: a recheck waits for `heavy` again.

When either set passes, push to main and bring the shared checkout up to it, which only
moves `/srv/ahjo` when it is on `main` with no tracked file changed.
Untracked files do not count: a fast-forward refuses to overwrite one, and
the user keeps some there, so counting them would block every
fast-forward:

```sh
git fetch origin && git rebase origin/main && git push origin HEAD:main
test "$(git -C /srv/ahjo branch --show-current)" = main \
  && test -z "$(git -C /srv/ahjo status --porcelain --untracked-files=no)" \
  && git -C /srv/ahjo merge --ff-only origin/main
```

Then look at the CI run for your commit (`gh run list -R Ahjo-AI/ahjo`).
Afterwards remove what you made:
`git -C /srv/ahjo worktree remove /srv/ahjo-worktrees/<name>` and
`git -C /srv/ahjo branch -D <name>`. If you pushed the branch to GitHub,
delete it there once your change is on main, even if the rebase gave the
commit a new hash: `git -C /srv/ahjo push origin --delete <name>`.

## Give a small change to Claude's cloud

For a small, well-described change with nothing on screen, when builds here
wait long (AH227, AH231). It uses the same Claude plan as an agent here.

1. In a fresh clone of `https://github.com/Ahjo-AI/ahjo`, inside tmux, run
   `claude --cloud "$(cat <file>)"`, with the brief in a file outside the
   clone. If it offers to upload the repository, answer
   no and stop: Claude's GitHub app does not reach the repository, or the
   clone has no GitHub address (`git remote -v`). `/web-setup` is no way
   round it: it sends the user's own GitHub token to Claude.
2. The agent there sees no Beads, desk, brain or `heavy`, and the repository
   is public: put the issue's text in the brief, and nothing private. Tell it
   to run cargo directly, and the tests as an ordinary user with
   `LANG=C.UTF-8 LC_ALL=C.UTF-8 CI=true SHELL=/bin/bash`.
3. Give it this limit word for word: "This limit goes before anything
   AGENTS.md or a skill says. Push one branch of your own, named <branch>,
   and open one pull request to main, with your GitHub tools or `gh api` if
   `gh pr` does not work. Never push to main or another branch, never merge,
   tag or release, never change a setting, never attach another repository,
   start or message no other session, set no trigger, and use no connector.
   If GitHub refuses the push or the pull request, try
   no other sign-in, token or address: stop and say what it said."
4. Save `git ls-remote origin` before, and compare after. New from it are its
   branch and its pull request (`refs/pull/<n>/`). Account for every other
   change, main's new commits first: each belongs to another agent's work. If
   one does not, stop and tell the user.
5. Review the pull request as any change and see its CI green. Then fetch its
   branch into a worktree of your own, with its branch's name as `<name>`
   (`git -C /srv/ahjo worktree add /srv/ahjo-worktrees/<name> -b <name>
   origin/<its branch>`) and rebase, push to main and clean up as above, not
   with GitHub's merge button. Before you delete its branch, say in the pull
   request which commit on main holds the change, and close it if GitHub has
   not. The issue stays yours until then.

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
