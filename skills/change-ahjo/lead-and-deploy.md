# Lead, try on Windows, deploy

The lead's part of [change-ahjo](SKILL.md): briefing lanes, trying a commit
on Windows, and putting main on the user's machine.

## Lead the work

Work that runs in parallel goes to lanes: one agent owns one outcome end to
end. A lane's brief stands on its own and names:

- the outcome and why, in the user's words where they gave them;
- what is known (files, commits, beads) and what is ruled out;
- the kit elements to use, so the lane extends the kit rather than its page;
- the stop conditions (`AGENTS.md`, Stop before building), and that a lane
  meeting one brings the decision back to the lead;
- that the lane looks at its screens on a private display, lands on main
  when green, chases any red run to its cause, and does not deploy;
- what to report: commits, screenshots, what it did not check;
- a screenshot folder of its own, named for its bead, so lanes never
  overwrite each other's.

When a lane lands a bead, the lead has the strongest model review it at
medium effort with the `code-review` skill, before the next bead, then
sends the findings it verified back to the same lane (the user's call,
AH29: a review after every bead caught a real fault almost every time).
The bead closes when its fixes land green on main. A check that can only
happen after the deploy belongs to the epic, never to a bead that others
depend on.

Pick the model by the work: the strongest for design, hard bugs and review;
a cheaper one for mechanical moves across many files. The lead reads each
lane's screenshots and tries the batch on Windows before deploying, and
deploys in batches, once or twice a day or when the user asks, with one
short note of what to try.

## Try it on Windows

Before every upgrade the lead runs the commit's Windows apps on this machine
and looks at every screenshot: Xvfb on Linux is not what the user sees.

```sh
skills/change-ahjo/try-windows <commit> --page 'sessions --session agent' \
  --page 'files --path README.md' --page relays
```

It builds the commit's node (in `~/.cache/ahjo-dev/try`) and Windows apps
(in `C:\Users\pertt\ahjo-try`), never the deploy builds, starts a scratch
node on a free port from 7350 with its own tmux server (sessions `shell`,
`agent`, `build`, `protos`), files and brain, and a fake desk, then Swarm, Desk and
Brain on the user's desktop with settings, logs and caches in a scratch
`%APPDATA%` and `%LOCALAPPDATA%` (their theme and size are copied, nothing of
theirs is written). Each `--page` is what `ahjo view open` takes, a `--path`
relative to the scratch files; `--app` limits the apps, and `--config` adds a table to the scratch
node's `config.toml`, such as a `[plugins.<name>]` to try a plugin. A Relays
try needs runs to show: `--relays <dir>` seeds the scratch node's relays
from a copy of `~/.config/ahjo/relays` (its `relays`, `runs` and `artifacts`
folders, a few MB), and `--root <path>` lets its Files read the attempt
folders and seats those runs point to (`relays/folder-attempts`,
`relays/seats`), read only. The screenshots,
`swarm-<page>.png`, `desk.png` and `brain.png`, go to the folder it prints,
with the build and node logs. It stops only what it started, by process
id, on any exit. A try takes about a minute when the try builds are warm;
a commit far from the last one tried adds its compile time. Tries go one at a
time: a second one says whose try it waits for and starts when that one ends,
so it needs no loop of yours. Run it as a background job, since the wait and
`heavy`'s queue can outlast your tool's time limit.

A journey is walked with `--step`s, run in Swarm in order after the
pages: `open` (as `--page`), `click <x> <y>` at the pixels of the last
screenshot, `dblclick <x> <y>`, `type <text>`, `key enter|escape|tab|...` and `shot <name>`
(`swarm-<name>.png`). Clicks and keys are posted to the scratch window
alone, never through their keyboard or mouse. They carry no Alt or Ctrl, so
a chord runs from the Keys panel: click Keys at the tab bar's right,
type the row's words and press Enter. `copied <x> <y> <x2> <y2>` drags over
text, prints what the app copied and puts the user's clipboard back as it
was; on a locked Windows no program gets the clipboard, so it fails, says so
and touches nothing. Take a first try's screenshot to find
the Keys button:

```sh
skills/change-ahjo/try-windows <commit> --app swarm --page 'sessions --session agent' \
  --step 'click 1419 55' --step 'shot keys' --step 'type report an issue' --step 'key enter' \
  --step 'type This panel will not close' --step 'shot report' --step 'key escape'
```

A step that starts with `desk` or `brain` runs in that app instead
(`shot <name>` then saves `desk-<name>.png`). A click lands in the deepest
window under its pixel, so a click on a web view's page reaches the page,
and `eval <script>` reads a value back from the app's web page through its
DevTools port, printed and kept in `eval.txt`. The fake desk opens on a
choice (`try-pick`) and publishes an HTML page (`try-page`): open it from
the list, then Comment, then a mark on its heading (the pixels are for the
default size):

```sh
skills/change-ahjo/try-windows <commit> --app desk --step 'desk click 157 265' --step 'desk wait 3' \
  --step 'desk eval document.title' --step 'desk click 907 53' --step 'desk click 1010 133' \
  --step 'desk shot marked' --step "desk eval document.querySelectorAll('[data-desk-mark]').length"
```

The scratch files hold two HTML prototypes for Files to run (ADR 0006):
`protos/counter/index.html` (its own css and js, an image in `my assets`, a
`<dialog>`) and `protos/cdn/index.html` (lodash from a CDN). Each counts its
button's clicks in `window.count`; the session `protos` prints both paths
to click. With several web views open, `eval` reads the one shown:

```sh
skills/change-ahjo/try-windows <commit> --app swarm --page 'files --path protos/counter/index.html' \
  --step 'click 700 160' --step 'eval window.count' --step 'shot counted'
```

`media/` in the scratch files holds silent fixtures for the media viewers
(made once into `~/.cache/ahjo-dev/try-media`): `big.mp4` (H.264, over
64 MiB), `clip.webm`, `voice.mp3`, `paper.pdf` (three pages), `odd.avi`
(MPEG-4 Part 2, over 64 MiB, which WebView2 does not play), `letter.docx`
and `bundle.zip`; the session `media` prints their paths to click. The
player's element is `#media`. `wait <seconds>` waits for what the app does
on its own. After Open in its Windows app, `launched <name>` finds the
program that took the newest copy (by its command line, by what holds the
copy open, an Explorer window on it, or else a packaged app or Windows'
Open with started since the copy was made) and says whether the copy is
as large as the file. It closes nothing: the user works on this desktop, so the
handler (name, pid, start time) is only reported and stays open. A
packaged app such as Media Player gets no path, and while their session is
locked shows no window. The apps' copies go to the run's own
`TEMP`:

```sh
skills/change-ahjo/try-windows <commit> --app swarm --page 'files --path media/odd.avi' \
  --step 'wait 2' --step 'click 652 224' --step 'launched odd.avi'
```

Their desktop sees little: each window shows on their main screen for about
30 ms before it is moved right of every screen, without taking focus, and
has a taskbar button while the try runs. A second Swarm beside theirs is
fine: the apps hold no lock or single-instance check.

## Upgrade the user's node

The node is the systemd user unit `ahjo`, listening on `127.0.0.1:7310`
(Windows Tailscale serves tailnet port 7300 to it). The remote connectors
reach its other door, `[node] connectors`, through a Cloudflare tunnel with
Access in front (`deploy/ahjo-mcp-tunnel.example.yml`): ChatGPT and Grok at
`/mcp/assistant`, Muse at `/mcp/muse`. ChatGPT keeps the tool list
it last loaded, so after changing a set press Refresh tools under
Plugins > Ahjo Swarm in ChatGPT's settings. Upgrade only to what is on main,
built in the deploy worktree, which holds nothing but main, together with
the Windows apps of the same commit, which the node hands to other machines
(the laptop installs and updates from it). The node hands out its own Linux
build too, and Linux machines that follow it update to it by themselves. Each deploy is a version, Ahjo 13,
the annotated tag `v13` on the deployed commit, whose message is its notes:
what moved, which the apps show after they update, in Settings, and
`ahjo version list` prints. `deploy` does all of it: it fetches, tags main, or
the commit of it given with `--commit`, as the next version, builds it in the deploy worktree and the Windows apps of the
same commit, upgrades the node, reads `ahjo version --json` once and pushes
the tag. Run it as one background job and wait for it to finish: while `heavy`
queues the builds it outlasts a foreground command. It stops at the first
failed step, so a failed fetch or build never reaches the upgrade and leaves
no tag. Where Host gives out this machine's room
(`/srv/data/host/settings.toml` is there), it stops too when the new build
cannot read Host's ledger, since every heavy job would be refused: run
`/srv/ops/host-admission/switch off`, deploy, and run it again with `on`.
From the upgrade on the tag stays, since the node may run it; if the
check or the push fails, deploy says so and how to push it.

```sh
/srv/ahjo/skills/change-ahjo/deploy --draft > draft   # the commits since the last version
# write the notes, from the draft, in a file of their own
/srv/ahjo/skills/change-ahjo/deploy --notes notes
```

The draft is material only: commit hashes and subjects written for agents,
never copied into the notes. The notes are written for the user: one change a line, each
`App or page: what you can now do or see` (`Desk: an answer whose session is
gone offers to start one in its project`). Several commits of one change
are one line; a review fix that changes behaviour stays in. A deploy that
changes nothing the user sees still gets one plain line (`Host: the meter now
records which GPU jobs gpu-lock admitted`). The repository is public and so
is every pushed tag: notes hold no private project's content, no prompts and
nothing about the user, as commit subjects do not. A commit already tagged
deploys again as its own version and needs no notes.

It is done when its last line says `deployed <build> as Ahjo <N>`: the node
runs the commit it built. Any other end, a non-zero exit or no such line, is
a failed deploy, whatever came before. `deploy --check <commit>` runs only
the check, to ask whether the node runs a commit.

The upgrade restarts the node, and any Desk or Brain server `ahjo install`
put here, and nothing else, so every tmux session lives on. A build that is not healthy in time is put back, with
everything else the upgrade replaced, and the upgrade fails with
`upgrade_failed`. So does an upgrade stopped with SIGTERM, SIGHUP or
Ctrl+C before all servers answer. After one that was killed, `ahjo installed`
says it was stopped halfway, and `ahjo upgrade` from the installed build puts
the old build back. `ahjo version` names
the build both the CLI and the node run. `--windows-apps` refuses builds
of another commit (`apps_mismatch`) before anything changes; the apps go
in `~/.local/share/ahjo/apps/windows/<version>/` and the upgrade checks the
new node hands them out. Run from the installed build (`ahjo upgrade
--windows-apps <dir>`) it puts them beside the running node and restarts
nothing, for when the Windows build came later.

The laptop installs once, in PowerShell, and then updates itself from each
window's Update, which shows when the node runs another build. The install
gives it `ahjo` on its `PATH` too, talking to this node. The node's tailnet
name is the one in `[node] names` in `~/.config/ahjo/config.toml`; the
line is:

```powershell
irm http://<tailnet name>:7300/install.ps1 | iex
```

`[node] desk` in the same file is the desk the installed Desk opens on, as
the laptop reaches it. The machine's addresses live only in that config,
never in this repository, which is public: a test fails on a real tailnet
name in any file. The user's own apps on
this machine are such an install; try a changed script with `AHJO_INSTALL_DIR`, `AHJO_CONFIG_DIR` and `AHJO_START_MENU`
set to a scratch folder, against a node of your own.

Where the install lives:

- Unit `~/.config/systemd/user/ahjo.service`, a link to
  `/srv/landmass-host/units/perttu/ahjo.service`, which is what `ahjo install` wrote;
  `boot.toml` there records it.
- Binaries in `~/.local/share/ahjo/bin`; `~/.local/bin/ahjo` links there.
- State in `~/.config/ahjo`: `config.toml`, `launch.conf`, the node id in
  `node`, relays, scheduled prompts, agent hooks and work reads. A `config.toml` edit
  takes effect at `systemctl --user restart ahjo`.

`ahjo install` is for a unit that must change. It refuses while the unit runs
another build, so upgrade first. Give it the unit's own `PATH`, and no
`XDG_CONFIG_HOME`, which would move the unit out of `~/.config/systemd/user`:

```sh
env -u XDG_CONFIG_HOME PATH="$(sed -n 's/^Environment=PATH=//p' /srv/landmass-host/units/perttu/ahjo.service)" \
  target/release/ahjo install --root ~/.local/share/ahjo --app target/release/ahjo-swarm
```

A changed unit is written over the link: copy it to
`/srv/landmass-host/units/perttu/ahjo.service`, link it back, run
`systemctl --user daemon-reload` and commit it there.

`ahjo uninstall` stops the unit and removes it and the installed binaries;
sessions and `~/.config/ahjo` stay. Never run it, `install` or
`upgrade` to try a change: the install tests (`bin/ahjo/tests/install.rs`) do
that against a stand-in `systemctl` with a unit, root and config of their own,
and are where a change to them is tried.

## The Windows apps

They are built with the node, as the upgrade above does, in the checkout
`C:\Users\pertt\ahjo-build`, whose origin is GitHub. On this machine the
apps live in `C:\Users\pertt\Ahjo` (the user's choice, AH29), where the
Start-menu entries and the taskbar pin point, each started bare; the install
script's default `%LOCALAPPDATA%\Ahjo` holds only Swarm's web view data
(`files-web`) here. `install.json` beside them names the local node
(`http://127.0.0.1:7310/`), so they update themselves like the laptop's: after
an upgrade with `--windows-apps`, each app shows Update in its top bar when the
node hands out another build, and the user presses it. Do not copy builds
over them or close their windows to deploy. Their settings are in `%APPDATA%\Ahjo`: `app.json`
(Swarm, naming the node `http://127.0.0.1:7310`) and `desk.json` (Desk) and `brain.json` (Brain, which kept them in
`%APPDATA%\ahjo-brain\settings.json` until ahjo-ctz: its first start, or
the install script, carries that file over and removes it once the new one is
written; `AHJO_BRAIN_CONFIG` names the file). A second Desk or Brain, started with
`--profile <name>`, keeps its own in `desk-profiles\<name>\` or
`brain-profiles\<name>\` there. Each app keeps its log
beside its settings (`app.log`, `desk.log`, `brain.log`), with every panic's message,
place and backtrace; the `.pdb` files in `C:\Users\pertt\ahjo-build\target\release` name the frames. A node whose protocol changed (`protocol` in
`/api/health`) needs the app built from the same commit.

Windows programs are not on this host's `PATH`; `W=/mnt/c/Windows/System32`.

WSL runs in Windows session 0, where a started window never shows. To start
an app on the user's desktop (only when they ask), use a one-off job in Windows Task Scheduler, then delete it:

```sh
$W/schtasks.exe /Create /F /TN ahjo-swarm-start /SC ONCE /ST 23:59 /IT /TR "C:\Users\pertt\AppData\Local\Ahjo\ahjo-swarm.exe"
$W/schtasks.exe /Run /TN ahjo-swarm-start
$W/schtasks.exe /Delete /F /TN ahjo-swarm-start
```

The app is connected when
`$W/WindowsPowerShell/v1.0/powershell.exe -NoProfile -Command "Get-NetTCPConnection -RemotePort 7310 -State Established"`
names its process.
