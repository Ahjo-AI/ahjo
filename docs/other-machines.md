# Use Ahjo from other machines

Your node is the machine that runs your agents, installed as the
[README](../README.md#install) says. Another machine can use it through the
app and the `ahjo` command line, and the terminals it shows are the node's.

## Reach the node

The node listens only on its own machine (`127.0.0.1:7300`) and has no login:
anything that reaches it acts as you. Reach it from another machine only over
a private network you trust, such as Tailscale: forward the port with that
network's own tools (for Tailscale, `tailscale serve`), or set `listen = "<address>:7300"` under `[node]` in
`~/.config/ahjo/config.toml` to the node's address on that network and
run `ahjo install` again, which writes that address into the node's unit
and restarts it (a plain restart keeps the address the unit was written
with). The `ahjo` command
line follows the node to its new address; the app on the node
itself looks for it on `127.0.0.1:7300`, so with another `listen` start it
with `ahjo-swarm --node http://<address>:7300`. [`SECURITY.md`](../SECURITY.md)
says what the node checks on each request and what it leaves to your network.

## Several nodes in one Swarm

Swarm shows every node in its Settings, under Nodes, side by side: their
sessions, files, issues, relays, processes and scheduled prompts. Add a node
by its address there and give it a name. Each machine's Swarm keeps its own
list, and the nodes know nothing of each other.

A node's switch takes its things out of this Swarm until you switch it on
again; its sessions and runs go on. Where you make something new, Swarm asks
which node it goes on.

## Windows

A node hands out the Windows apps of its own build, and the Windows machine
updates from it, so both stay on the same version. Nodes do not make these
builds themselves; you put them there once per build:

1. On Windows, with [rustup](https://rustup.rs) and the Visual Studio C++
   build tools it asks for, clone this repository, check out the node's
   commit (`ahjo version` names it after the `+`) and build:

   ```powershell
   git clone https://github.com/Ahjo-AI/ahjo; cd ahjo
   git checkout <commit>
   cargo build --release -p ahjo -p ahjo-app-swarm -p ahjo-app-brain -p ahjo-app-desk
   ```

   The four programs are then in `target\release`: `ahjo.exe`,
   `ahjo-swarm.exe`, `ahjo-brain.exe` and `ahjo-desk.exe`. Copy them to a
   folder the node can read.

2. On the node, hand them to it. This restarts nothing:

   ```sh
   ahjo upgrade --windows-apps <folder holding ahjo.exe, ahjo-swarm.exe, ahjo-brain.exe and ahjo-desk.exe>
   ```

   It refuses builds of another commit. From WSL on the same PC, the
   Windows build folder is under `/mnt/c/`.

3. On the Windows machine, in PowerShell:

   ```powershell
   irm http://<your-node>:7300/install.ps1 | iex
   ```

   The script comes in plain HTTP, which is why the network must be one you
   trust (Tailscale encrypts it). It needs no administrator rights. It puts
   the apps and `ahjo.exe` in `%LOCALAPPDATA%\Ahjo`, adds that folder to
   your `PATH` and the apps to the Start menu. The Brain and Desk apps come along and need
   a server each on your node, from the first release after 0.1.0. Set them up
   there with the README's lines for [Desk](../README.md#-ahjo-desk) and
   [Brain](../README.md#-ahjo-brain), before you run this one. Update, in the
   app's top bar, brings everything to the node's build; running the line
   again repairs an install.

   On the PC whose WSL holds the node, use `http://127.0.0.1:7300/install.ps1`:
   the Desk app then opens on your desk. On another machine it needs an
   address that reaches the desk's server, which listens on
   `127.0.0.1:7320`. Forward that port with your network's own tool (for
   Tailscale, `tailscale serve`), even if you set `listen` for the node. Give
   the name the other machine uses as `hosts = ["<your-node>"]` under
   `[server]` in `~/.config/ahjo/desk/main.toml`, and put
   `desk = "http://<your-node>:<port>"` under `[node]` in
   `~/.config/ahjo/config.toml`. Restart both services (`systemctl --user
   restart ahjo-desk-main ahjo`) before you run the line.

## Linux

Another Linux machine can follow your node: it runs a node of its own, with
its own sessions, on your node's build, and keeps to it. Your node hands out
the build it runs from when `ahjo install` puts it in place, and each upgrade
hands out the new one. On the other machine, in a terminal, with Tailscale
running:

```sh
curl -fsS http://<your-node>:7300/install.sh | sh
```

The line comes in plain HTTP, as the Windows one does, which is why the
network must be one you trust. It fetches `ahjo` from the node, checks it
against the SHA-256 the node gave with the script, and runs `ahjo install
--follow http://<your-node>:7300` (add `ahjo install`'s flags after
`sh -s --`). That asks Tailscale which machine holds the node's address and
records its tailnet name, installs the node's build as the systemd user unit
`ahjo` with `ahjo-swarm` beside it, and starts the unit `ahjo-follow`.
Outside WSL it first asks for lingering (`loginctl enable-linger`), as the
release's install does, so the machine serves and updates while nobody is
logged in. When your node hands out no build, the line says why and fails.

From then on the machine updates by itself: whenever your node runs another
build, it takes it, checks each file against the node's manifest, and
replaces its own node and commands the way `ahjo upgrade` does, putting the
old build back if the new one fails. Terminal sessions live on through both.
An open app keeps running; it starts as the new build next time. A machine
that was off catches up when it starts. Only the machine Tailscale names as
your node is asked; another answering on its address is refused.

- `ahjo upgrade` updates from the node now.
- `ahjo upgrade --automatic off` stops updates by themselves on this machine;
  `--automatic on` starts them again, and catches up at once.
- `ahjo installed` says which node the machine follows and how its last
  update went.
- `ahjo uninstall` takes it all away, the following too.

A Linux machine can instead be a node on its own, installed from a release
with the README's command and updated with `ahjo upgrade --release latest`.
It then keeps to the releases, not to your node.

For a machine that only uses your node, with no node of its own, build
`ahjo` from source with the tools the README's
[Build from source](../README.md#build-from-source) names:
`git clone https://github.com/Ahjo-AI/ahjo && cd ahjo`, check out the node's
commit (`git checkout <commit>`) and build with
`cargo build --release -p ahjo`. Copy `target/release/ahjo` into a folder on
your `PATH`, such as `~/.local/bin`, and in that same folder write
`install.json` holding `{"from": "http://<your-node>:7300"}`. Every
command then goes to that node. Do not run `ahjo install` there: that makes
the machine a node of its own.

## Every machine in one view

On your node, `ahjo installed` lists after its own products each machine
that installs from it: its products and their versions, whether it is
current or behind your node's build, its last update and the error if that
failed. A Linux machine that follows the node tells it after each update,
and twice a day while it updates by itself; the Windows apps tell it when
they check for an update, which they do when they start, when a window
comes forward and every six hours while one is open. A machine not heard from for over a day shows as offline,
with when it was last seen: one switched off, one whose updates were turned
off with `--automatic off`, or a laptop whose apps stayed closed.

## With an agent

[setup-with-an-agent.md](setup-with-an-agent.md) walks a coding agent through
the same steps, and through teaching your agents the `ahjo-swarm` skill.
