---
name: desk
description: Ask the user for a decision or feedback on the Desk, act on the answer, and report how a piece of work ended. Use when you need a decision from the user, when you post or revise an ask, when you handle an answer, or when work you lead has finished, failed or is blocked.
---

# Desk

The Desk is an app where the user answers questions from agents. Each question
is called an ask. The user usually opens an ask some time after you post it, in
between other projects, and has not read your session. Put everything they need
to answer into the ask itself.

`desk help` lists the commands. [Asks in detail](references/asks.md) explains the file format
for several questions in one ask, documents to mark up, picture comparisons,
replies to marks, hands jobs and Completion notices.

## Write an ask

Name each option after what the user gets by picking it, and add its drawback.
When the options would feel different in use, give a short example of each: a
line of dialogue, or what the screen says. Then say which option you recommend
and why. Mention what you don't know only if it could change the answer.

If the ask would change an earlier decision or a written rule, quote the
current one, say where it is written, and say what would be different.

Explain or replace every name that comes from your own work, such as a version
label, a file, a Bead or a component. The user doesn't know what "B2" is.

This ask failed. The user answered: "I do not understand what the recommendation
is and what I am choosing if I pick B for example."

> B2 fixes B's two flaws. B's rule: the eye stays fixed indoors and each fire
> lights only around itself. How dark may the corners be?
> - A. B's path; dark corners are fine, build more light
> - B. B's path, but a faint floor so corners read
> - C. Keep main's approach and tune it

This version, adapted from the one the user then answered, is clear:

> Today the game brightens every room automatically, so rooms look lit from
> nowhere. Where should indoor light come from?
> - A. Only from what the player builds, such as a hearth or torches. A room
>   with only a hearth has dark corners at night. A few torches fill it.
> - B. The same, but corners are never fully dark.
> - C. Keep the automatic brightening.
>
> I recommend A, because building lights then changes how a home feels.

When the decision is about something the user can see or play, attach pictures, a
clip or a build. Show every option with the same content, so that only the
difference you are asking about changes. Give each picture a caption that says
what it shows. Look at every picture before you post it. For screens, also run
`ui-check --ask <payload.json>`.

You can put several questions in one ask. Each must make sense without the
others. "Anything about this week?" failed because it didn't say what it
referred to or what the user was deciding.

Write the ask for someone who knows nothing about your work.
Check that you could say what would happen after picking each option.

Use very simple language.

## Act on the answer

`desk show <id>` prints the answer, comments and marks. Read all of them. A
comment can change what the picked option means.

If the user didn't understand the ask, write a new version from the beginning and
post it with `desk ask --round <id>`. Use the same command when the answer
leads to a follow-up question, and reply to each mark.

Carry out the decision, and update the documents, Beads and open asks that say
something different. Then run `desk close <id>`. The Desk saves the answer in
the Brain by itself.

If you take over another session's work, run `desk take <id>` so that answers
come to your session.

## Report how work ended

When work you lead has finished, failed or become blocked, post one Completion
notice on its root Bead with `desk ask --kind completion`. Settle the Beads
before you post, because closing the notice can end your session. Say:

- what the user can do or see that they couldn't before, or what stopped the work
  and what would get it moving
- what you checked and what you didn't
- what you learned that would change how we work, if anything

The user answers with **Close work**, which means the notice is read, or **Send
back**, which means the work isn't done. After Send back, reopen the Bead, fix
what the user describes and post the next round.
