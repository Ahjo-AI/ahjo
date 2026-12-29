# Ahjo

Make Ahjo an exceptional place for agents to work and for Perttu to work
with them. Swarm, Desk and Brain share one kit. See `VISION.md` for purpose,
`DESIGN.md` for the experience, `ARCHITECTURE.md` for boundaries and
`CODING_STANDARDS.md` for review.

Use your own worktree. The shared checkout is for integration.
`skills/change-ahjo/SKILL.md` covers setup, checks and landing.

## Protect live work

Sessions must survive. Tests use private tmux servers and nodes through
`kit/testkit`, fake external programs and stay off the real fleet and
Tailscale. Inspect UI changes against your own node on a private display.

## Stop before building

Bring the lead changes that cross an architectural boundary, need a new
kind of Kit interaction, risk irreplaceable data, change a shared contract
or affect other clients of a tmux session. Extend existing Kit elements
and make reversible design choices within the agreed intent yourself.

## Delivery

Verify what changed. Read prose in context. For code, run the relevant
checks in the change skill. Investigate failures, including flakes. Fix
a broken main forward. Tell affected owners when a contract or Kit
interface they use changes.
