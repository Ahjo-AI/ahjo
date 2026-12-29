---
name: desk
description: Asking Perttu (WisQi) for a decision or a reaction on the decision desk, reading his answers, marks and rounds, and telling him how a piece of work ended with a Completion notice. Use when work needs his call, when you post or re-round an ask, when you act on an answer, or when work you lead has finished, failed or is blocked from its objective.
---

# The desk

`desk` works for the project of the folder it runs in; elsewhere, name it with
`--project`. Every command and flag: `desk help`. The `--file` payload,
grilling rounds, hands jobs, Completion notices and documents to mark up:
[asks in detail](references/asks.md).

## What goes to him

Open questions about what the game is (its vision, design, story, look and
feel), taste, and real tradeoffs. Mechanisms and implementation stay with
the agents; asking him to judge those is a recorded complaint. Inside what
is settled, agents judge their own work.

Any question you put to him goes on the desk, the last of a session too:
he reads the desk, not your terminal (AH113).

Foundational models (the vocabulary, what the work's parts are) are his too.
Bring them after your own best pass from first principles, ending with where
you hit your limit and your lean on each. Read every text you post, as you
look at every picture.

Before posting, put the question to the brain (`brain ask "<question>"`,
and `brain search` on its words) and write what it holds into the ask, with
the slugs, so he answers only what is still open. KQ169 Q3 asked how the
maker decides an item's numbers while the brain had held records on it for
a month (ctx-vqj).

For Wealth (Plutus, its agent, posts there) that is what the money is for: goals, the risk
he will bear, which theses to hold, and every trade. Ledger work and research
method stay with the agents. The brain keeps asks word for word, so they
carry no holdings, balances or account details.

## The shape of an ask

- One question, in his words where they exist, with its Bead.
- Boring, understandable language: whole sentences that say what happens
  on screen, with every name spelled out ("opens in Swarm's Files tab", not
  "a link from there to Files"). A reader who has not seen your work must
  follow every option and the recommendation without asking (AH57).
- Quote him only from his own answers. Text he pasted or relayed (a ChatGPT
  draft, another agent's brief) is named by its source, never "you said" (AH39).
- A few made options in the real medium: images, short clips, a playable
  build, never a description of something not yet made. Options that are
  looks for the same thing show the same states with the same content, one
  picture per state with every option side by side and labelled, in a dark
  and a light theme; images, not HTML, unless he asks to try one. Put them
  side by side yourself before posting and check only the look differs
  (AH84: five looks each with their own content could not be compared).
- Your recommendation, and why, in a line.
- A `--caption` on every picture and clip: what it shows, in a line
  ("Option B at dusk, from the path"). He reads it under the picture, and it
  is all the brain keeps of it.
- It reads on a phone: short title, short text, media he can tap.
- The desk copies every file an ask shows as you post it, so what he sees
  stays as it was; changing the file later changes nothing on the desk. Keep
  your own under `evidence/<bead>/` in the project's work folder. An `.html`
  page brings every file in its folder except those whose names start with a
  dot (at most 2,000 files and 1 GB, no links to other folders): give it a
  folder of its own, or name one as `root`.
- Several questions at once (a grilling round) go as one grill ask:
  `desk ask --file round.json` with `"kind": "grill"` and `"questions"`, each
  with its options, media and recommendation ([Grilling rounds](references/asks.md#grilling-rounds)). Not
  as a `--text` page of Q1..Qn.
- A document for him to mark goes as `--text`; a revision goes as
  `ask --round` on the same number. A draft of a project doc is written as
  that doc (`writing-for-agents`, Foundational documents), never as a reply to him: what you would
  say to him goes in the question (SQ6).
- Two pictures he should compare say how, with `--compare` (or `"compare"`
  on the ask or on one grill question): `swipe` when they show one spot and
  he judges a detail (a line he drags across shows both); `fade` when two
  takes differ a little (one fades over the other); `side` when the
  compositions differ. The Desk app opens his compare in that mode (AH42).
- A new round answers each of his marks where he made it: `--reply MARK TEXT`
  per mark of the round before (`desk show ID --json` gives each mark's `id`), and
  `--done MARK` when it is dealt with. The Desk app shows your reply at his
  pin, hollow when done, and holding the pin shows the old picture there.
  In a `--file` payload: `"replies": [{"mark", "text", "done"}]`.
- Work for his own hands (a fit, a model on his laptop) goes as a hands ask
  with its job folder ([Hands jobs](references/asks.md#hands-jobs); for Korpi, `tools/hands/README.md`).
- A step that needs root goes as a `do` ask on the desk of the store that
  owns the Bead (a project with no desk of its own is under
  `[desk.desks.<key>.stores]` in the desk server's settings, mostly srv's): the
  exact command in the question, what it changes, and that he runs it in his
  own terminal. Never ask for a password, and
  never paste one back from an answer (SQ10's answer held one). A root step
  that repeats becomes a reviewed script owned by landmass-host with a passwordless sudo rule for that exact command.
- An ask for his approval to land a change shows the finished result as it
  will land, and one view of what changed and where each part went. It comes
  after every check the plan promised has run, with the results in it. A
  check that cannot run first is named, and he decides whether it may wait
  (ahjo-4wz2).

`desk ask` has Claude Haiku read the ask's words once before it posts: the
title, question, recommendation, options, captions and any `--text` document,
against this skill and his `communication` and `interface-taste` pages. If it
finds something, nothing is posted and you get its findings. Fix what holds,
judging each one yourself, and post again with `--no-review`. That is the
only round: never run the read again to get a cleaner result. The flag also
skips the read outright; do that only for a reason you can name (Perttu,
2026-12-06, desk-0nn).

The same read hands you what our written sources (foundational docs,
glossaries, decision records) already say about the ask, as passages with
their file and exact words. It decides nothing; you do. Where one applies,
the ask quotes it: "As <doc> says: ..., so ...". He still sees the ask when a
passage seems to settle it, and the quote lets him say the passage is wrong
or that his view has changed (AH76). One that does not bear, you leave out.

When you make a screen, leave out a second line under a title, heading or
value unless it tells something the title does not. Perttu's examples of lines
that go (SQ48, brain page `interface-taste`):

- "Desk" / "What agents are asking of you"
- "15% battery left" / "The totem goes dark soon"
- "Answered" / "What Perttu said, in his words"
- "Issues" / "Drag across the days to see what moved"

Before posting screens of an interface, run `ui-check --ask <payload.json>`
(or on the images) and look at every picture yourself. It catches about half
of the text that adds no information ("YOU DECIDE", "Your lean") and most
cut-off text; a clean result means no obvious noise, not approval. Fix the real
flags. What he rejects, in his words: the brain's `interface-taste` page.

When he offers a review window, put forward what already exists.

## Telling him how the work ended

The lead of a meaningful piece of work posts a Completion notice on its root
Bead when the work **finished**, when it **failed**, or when its objective is
**blocked**: it cannot be reached until something changes. He wants to hear
of all three, with the retro's findings in the same notice (AH161, SQ56).
One piece of work gets one notice; its steps and trivial fixes get none of
their own. Three cases:

- The level editor must open the studio's old maps, and the only program that
  reads them no longer runs. The menus and the new map format still go on.
  The objective cannot be reached: post a **blocked** notice now.
- The sound Bead waits until the menu Bead under the same root closes. It
  waits its turn: link the blocker and post nothing.
- Only he can say whether the hero may die for good. That is a question: post
  an **ask**. If the whole objective is stuck on it, post a blocked notice
  too, naming the ask by its number.

Before you post:

1. Check the root Bead's acceptance criteria one by one. For a finished
   notice they are all met and the work is live where it has a place to run.
2. Run the `retro` skill on the work. Its findings, and what became of each,
   are the notice's `--retro`.
3. Settle the Beads now, since his Close work may end your session. Finished:
   close the root and the Beads under it; only work outside its objective may
   remain, open if available or deferred with a reason if deliberately set aside. Failed: close the root, saying why it was
   not completed. Blocked: keep it blocked, linked to what it waits on.
4. Write it for someone who has not followed the work. **Outcome**: what he
   can now do or see, or what stands in the way and what would move it.
   **Evidence**: what you checked and how, and what you did not check. Add
   pictures of anything he can see.

`desk ask --kind completion` posts it; its fields and an example are in
[Completion notices](references/asks.md#completion-notices). Leave your session open: his reply
comes to it.

- **Close work**: he has taken note; a blocked root Bead stays blocked until
  it can go on. His words on it are kept, and are not an instruction.
  Pressed in the Desk app, it ends the sessions that were started for the
  work, after showing him which; leave them to him.
- **Send back**: the work is not done. Reopen the root Bead if you
  closed it, act on his words and marks, then post the next round.
- Blocked work can go on again: `desk withdraw` the notice, go on, and post
  its next round when the work ends.

## Taking over another session's asks

When you take over asks from a session that is gone (after a restart, or
started for an answer whose session had ended), run `desk take <id> ...` in
your own session first, so his next answer is announced to you and not to a
missing session.

## Asks he dropped

He can drop an ask without waking its agent. The lead of its work (or Athena)
looks with `desk list --dropped`, tidies up what the ask left (its Bead, any
work waiting on it), and ends it with `desk close <id>`, or `desk withdraw <id>`
if the question no longer stands.

## After he answers

1. `desk show <id>` (and its composite PNGs when a mark's shape matters).
   Read every pin and mark before acting or asking again: `+ 5 pins` on an
   answer line means he marked the pictures, and his words may be only there.
   A grilling round prints them under that answer, others after the media (AH156).
   `WisQi: marks only` means no verdict: his marks and words are the answer.
   A `stamp keep`, `stamp lose` or `stamp unclear` mark is his heart, cross
   or question mark on that spot of the picture: keep it, lose it, or make it
   readable, without words unless he added some.
   `WisQi: answered elsewhere` means he answered in your session or by voice:
   act on that, and on any note he added.
   A rendered prototype goes as an `.html` media item; he can mark its
   elements, and `show` names each by its selector and words.
2. The desk has already put the round in the brain, word for word
   (`evidence/desk/<project>/desk-<project>-<id>.md`). Don't copy it; in the
   project's round page write only your short reading of what it changes, linking `[[desk-korpi-kq69]]`.
3. Do what his answer decides, in the same piece of work. Read his words, not
   only the pick: a note can narrow or defer what the option said. Edit a
   foundational document (vision, design, architecture, glossary, agent rules,
   coding standards, security) only where his answer changes what it says we
   aim for, a boundary or a trade-off, and have that edit reviewed before it
   lands. His answer has landed when no doc, active Bead or open ask still
   says the opposite.
   When his answer asks for a skill only he starts, such as `/retro`, the
   answer is his go: read that skill's `SKILL.md` and follow it. Such a skill
   still starts only when he asks for it (AH113).
4. Track acceptance, integration into maintained sources and implementation separately. Close the decision Bead once the answer is accepted, integrated and any implementation has its own Beads. Close those only on verified outcomes. Then `desk close <id>`.
5. Carry what he decided to completion along the loop
   (`/home/perttu/skills/docs/the-loop.md`): a question still open goes back
   to the desk now; once it is clear, Beads, their review, the build, code
   review and close. Closing the ask is not the end: a decided Bead left open
   is the limbo he rejected (AH64, srv-aip6). When you cannot carry it
   yourself, hand it to an owner who will, and say who.
