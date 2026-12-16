# Use Ahjo from other machines

Your node is the machine that runs your agents. Another machine can use it
through the app and the `ahjo` command line, and the terminals it shows are
the node's.

## Reach the node

The node listens only on its own machine (`127.0.0.1:7300`) and has no login:
anything that reaches it acts as you. Reach it from another machine only over
a private network you trust, such as Tailscale: forward the port with that
network's own tools (for Tailscale, `tailscale serve`), or set `listen = "<address>:7300"` under `[node]` in
`~/.config/ahjo/config.toml` to the node's address on that network and
restart the node (`systemctl --user restart ahjo`). The `ahjo` command
line follows the node to its new address; the app on the node
itself looks for it on `127.0.0.1:7300`, so with another `listen` start it
with `ahjo-swarm --node http://<address>:7300`. [`SECURITY.md`](../SECURITY.md)
says what the node checks on each request and what it leaves to your network.

## Windows

A node hands out the Windows apps of its own build, and the Windows machine
updates from it, so both stay on the same version. Nodes do not make these
builds themselves; you put them there once per build:

1. On Windows, with [rustup](https://rustup.rs) and the Visual Studio C++
   build tools it asks for, clone this repository, check out the node's
   commit (`ahjo version` names it after the `+`) and build:

   ```powershell
   git checkout <commit>
   cargo build --release -p ahjo -p ahjo-app-swarm -p ahjo-app-brain -p ahjo-app-desk
   ```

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
   your `PATH` and the apps to the Start menu. The Brain and Desk apps come along but need servers that are
   not published yet. Update, in the app's top bar, brings everything to the
   node's build; running the line again repairs an install.

## Linux

Clone this repository, check out the node's commit and build `ahjo` with
`cargo build --release -p ahjo`. Copy `target/release/ahjo` into a folder on
your `PATH`, such as `~/.local/bin`, and in that same folder write
`install.json` holding `{"from": "http://<your-node>:7300"}`. Every
command then goes to that node. Do not run `ahjo install` there: that makes
the machine a node of its own.

## With an agent

[setup-with-an-agent.md](setup-with-an-agent.md) walks a coding agent through
the same steps, and through teaching your agents the `ahjo` skill.
