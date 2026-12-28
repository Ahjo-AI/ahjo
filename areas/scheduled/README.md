# Operations

Operations is the tab of Ahjo Swarm that shows everything the machine does on
its own, on one calendar: the prompts it sends to agents and the host's
timers, past and coming. This page says what Operations is for and what good
looks like, not how it works. It was agreed on desk AH79 (December 2026),
from the brief of 2 December 2026.

## What Operations is for

Agents, backups, the brain's jobs and other timers run on this machine
without anyone starting them. Operations is the one place to see what is
planned, what is happening and what has happened, and to plan new prompts for
agents. It is a calendar first, and it works the way Outlook and Google
Calendar work, so nothing about it has to be learned.

## What good looks like

1. **It is a calendar.** A week of days and hours, with an agenda of the same
   things as a list. Every hour is the same height, so distances measure
   time. Things that happen at the same time sit side by side. When a stretch
   is crowded, the user zooms in; the time scale never bends.
2. **Things that run every few minutes stay out of the way.** A timer that
   runs every few minutes or hourly is one thin row across the top of the
   week, like an all-day event, with a mark where a run failed.
3. **Making a prompt is like making a calendar invite.** Click a time slot,
   pick the target session and write the prompt; that is enough to save it.
   The slot fills the time, which is typed over as in the panel: both have
   the same editor.
   From there it repeats the way an invite does: once, daily, weekdays,
   weekly, monthly, with cron only as an advanced choice, and the right time
   zone.
4. **Anything shown can be opened.** Clicking any prompt, send or timer opens
   what it is in a popup beside it, floating over the week: its purpose, who
   does it, its schedule, its state and its history. The calendar stays in
   view. On this page nothing opens in the window's panel for this; browsing
   a calendar through the panel is tedious.
5. **Everything can be right-clicked.** Every prompt, send, timer and empty
   slot has a right-click menu with what can be done to it there.
6. **Moving works as in a calendar.** Dragging a send of a repeating prompt to
   another time asks, as calendar apps do, whether to move only this one or
   the whole series.
7. **Links lead somewhere.** Any link in a prompt, a send or a timer's output
   is clickable and opens the file in Files in the window's panel.
8. **It is beautiful and calm.** It feels like a crafted product worth using,
   not an administration screen or a set of forms. Beauty comes from clarity,
   proportion, type and spacing, not from decoration. Kinds are told apart at
   a glance by their shape and states by their colour, and the page stays
   calm when the machine is busy. Empty, loading and error states get the
   same care as the week. Its popups have character, not a generic look.
9. **It works on every machine and theme.** A failure on a second node shows
   as clearly as one on this machine, and every theme reads well.

## The panel beside a session

Beside any other page, the panel answers one question: what is going to be
sent to this session, and when? A prompt to a session is thought of while
looking at that session, so it is written there, and the user stays there.

- A new prompt comes first, its session filled in and the keyboard in the
  text. Its time is typed the way it is said (`130`, `2h`, `fri 9`), or is one
  press: in an hour, tonight, tomorrow morning, or when the limit of the
  session's harness resets. What the time means stands beside it as it is
  typed. Repeating is behind Repeat.
- Under it are the session's prompts, those that failed or are held first,
  with why, then the coming ones, then its last sends. Each is edited, sent,
  paused or deleted where it stands.
- It follows the focused session. A prompt with something written in it stays
  with the session it was written for.
- It has no timers and no calendar: Open in Operations leads to those.

## Limits

- Operations shows only what the machine does on its own. A relay run is
  started on purpose, so it shows on the Relays tab, not here.
- It shows only what the owner of an operation can say: a coming send only
  where its schedule says when, a past one only where it was recorded.
- Host owns the timers: the node's host area reads them, and Processes shows
  them as processes. Operations shows their activations and never changes them.
- It reuses the scheduler that exists. It is not a workflow builder, an
  automation platform or a link to outside calendars.
