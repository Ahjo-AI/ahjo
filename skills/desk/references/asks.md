# Asks in detail

`desk` (on the PATH as `~/.local/bin/desk`) works for the project of the folder
it runs in: the game's repository, any of its worktrees, or its work folder.
A project with its own Beads store but no desk (Context Citadel) uses the desk
whose `stores` setting names that store's folder. Elsewhere, pass `--project agentquest` or set `DESK_PROJECT`.

```sh
desk ask --bead aqg-example --kind look --title "Does the pool read as water?" --media /srv/games/agentquest-work/evidence/example/pool.png --caption "The cavern pool at noon, from the entrance"
desk inbox --as my-lane
desk show Q184
desk ask --round Q184 --title "Does the revised pool read as water?" --media /srv/games/agentquest-work/evidence/example/pool-v2.png
desk show Q184 --round 1
desk show Q184 --all-rounds
desk reply Q184 "I have reduced the reflection at your mark."
desk close Q184
```

Before posting, `desk ask` has Claude Haiku read the ask's words once (title,
question, recommendation, options, captions, replies, grill questions and any
`--text` document) against the desk skill and Perttu's `communication` and
`interface-taste` pages in the brain (about 15 seconds). A clean read
posts. Findings are printed and nothing is posted (exit 1): fix what holds and
run the same command again with `--no-review`, which posts without a second
read. A read that cannot run also stops the post and names `--no-review`.
What reads, with which model and against which files, is in the server's
settings (`[desk.check]`).

In the same round, Claude Sonnet reads the ask against our written sources:
`/srv`'s root documents and, in the repository that owns the
ask's Bead, its root documents, `docs/`, `docs/adr/` and `design/` areas. The
passages that bear on the ask and that it does not already quote are printed
with the findings, each with its file and exact words. It points at what is
written and decides nothing: the agent quotes what applies ("As <doc> says:
..., so ...") so Perttu sees it, and posts with `--no-review`.

`ask --round Q184` posts a new round under the same number and reopens the
ask. Supply a fresh title, question, media and options; omitted media, options
and recommendation start empty. Bead, kind and project carry forward unless
supplied (the Bead must stay the same); so does the author, unless the round is
posted from tmux or names a session, which then becomes the author. Each prior round keeps its
answer, discussion, marks and media. The page shows the latest round first, with
older rounds folded beneath it. `show` and export print the latest round;
`show --round N` selects an older round and `show --all-rounds` prints the
whole stack, latest first. `show --json` includes history. Re-rounding also
appears in readers' inboxes. Browser drafts belong to individual rounds.

Each reader has its own cursor. `inbox` prints only changes since that reader's
last read; `inbox --all` shows open asks without advancing it. `show` prints
the answer, comments, normalized marks and one composite PNG path per marked
media. A marked clip's composite contains its first 12 marked moments. Read those PNGs
when a mark's shape matters. `--json` returns full data instead. An answer
line counts the marks on the pictures (`picked Not quite + 5 pins`; `marks`
when not all are pins), and so does the note on the Bead. In a grilling round
the marks on a question's pictures, and their composite, print under his
answer to that question.

Once he has marked or written something, he can send it without a verdict or
an option (**Send answer**, or **Send my marks only** on a document in the
Desk app; `marks` in `--json`). `show` and export then
print `WisQi: marks only` (or `words only`) and a line saying that his
marks, words and comments are the answer: read them as his direction.

In the native Desk app he can also stamp a spot of a picture from its
right-click menu: Keep this, Lose this or Unclear (kind `stamp`, with `stamp`
`keep`, `lose` or `unclear`). `show` prints `stamp keep` and so on in the mark
line, and the composite draws a heart, a cross or a question mark.

A new round answers his marks at their spots: `--reply MARK TEXT` for each
mark of the round before, `--done MARK` for one that is dealt with (`replies`
in a `--file` payload, each `{mark, text, done}`). The desk keeps the mark as
he left it (`was`), its picture's path (`was_path`) and the media of this round
it stands on (`media`: the same path, else the same place in the order). The
Desk app shows the reply at his pin, hollow when done; holding the pin shows
the old round's picture under it.

Two pictures he compares open in the ask's `compare` mode (`--compare`;
`swipe`, `fade` or `side`, also per grill question): swipe for one spot seen
twice, fade for takes that differ a little, side for different compositions.

In the native Desk app he can drop files anywhere on an open ask or paste
a picture (Ctrl+V). Up to 20 files go with an answer, up to 25 MB each.
`show` prints `Attached: <name>` under his answer and, below, `File <name>:
<path>` for each. Read them as part of his answer (`answer.attachments`
in `--json`). The desk keeps its own copy of each. Only pictures display inline.

An ask posted from a tmux session records that session's name (`session`;
`--session NAME` or `DESK_SESSION` names another) and, from inside tmux, where
it lives (`tmux`: socket, session id, creation time, pane). `desk ask` prints
the session it tied the ask to. When he sends an answer from the native Desk
app, it types a one-line note into that session through Ahjo Swarm, so you
need not poll; `desk wait` works as before. The desk keeps the
name the session was asked under; the app finds the session by `tmux` (by
name when the ask has none), so a renamed session still hears, and another that a restarted tmux server gave its
id to does not.

A session that takes over asks from one that is gone (after a restart, or
when an ended session's ask is answered) runs `desk take Q184 Q185`: each ask
is tied to the session `take` runs in, so the note on his answer comes there.
`--session NAME` ties them to another session by name. The Desk app does the
same when it starts a fresh session for an answer.

`desk reply` records the tmux session it runs in (`session` on the comment) and
names the reply after it, else `agent`; `--author NAME` gives another name, shown
beside the session. Only agents reply this way, so the login name and WisQi are
refused: his words come from the desk.

He may answer in your session or by voice instead and mark the ask
**Answered elsewhere** (`elsewhere` in `--json`), perhaps with a note: `show`
prints `WisQi: answered elsewhere`. His answer is in what he told you there.

A rendered page (an `.html` media item, with its folder as `root` for its
assets) shows in the browser here and inside the native Desk app on Windows,
where he can mark an element of it: such a mark also carries the element's
CSS `selector` and its words (`quote`), and `show` prints both. A mark on a
paused clip carries its `time` in seconds and its `frame`.

For a decision, put the shared media before the first `--option`, and each
option's media immediately after that option. Or use `desk ask --file ask.json`:

```json
{
  "bead": "aqg-example",
  "kind": "decide",
  "title": "Which water treatment belongs in the cavern?",
  "question": "Compare the reflections and shoreline in these two views.",
  "media": [],
  "options": [
    {"name": "Quiet", "why": "Keeps the floor readable", "media": [{"path": "/srv/games/agentquest-work/evidence/example/quiet.png", "caption": "Dim reflections, dry stone rim"}]},
    {"name": "Bright", "why": "Makes the pool obvious", "media": ["/srv/games/agentquest-work/evidence/example/bright.png"]}
  ],
  "recommend": "Quiet"
}
```

What is asked goes in the file: a flag such as `--text` or `--title` beside
`--file` is refused. `--asked-by` and `--session` fill in what the file leaves out.

`--caption TEXT` after a `--media` says in a line what that picture or clip
shows (in a payload, a media item `{"path": ..., "caption": ...}`). He reads it
under the picture, and it is what the brain keeps of the picture.

## Grilling rounds

A grilling round is several questions in one ask, each with its own options,
media and recommendation; it replaces the `--text` page of Q1..Qn with lettered
options. Post it with `desk ask --file round.json`:

```json
{
  "bead": "korpi-example",
  "kind": "grill",
  "title": "A home in the korpi, round 3",
  "question": "Four questions on building and the forest.",
  "questions": [
    {"title": "How do Ahti's hands lay a log?",
     "question": "Three control schemes over the engine frame.",
     "options": [
       {"name": "Hammer and menu", "why": "Valheim's way", "media": [{"path": "/srv/games/korpi-work/evidence/example/controls-A.jpg", "caption": "Hammer out, the piece menu open"}]},
       {"name": "Carry and set", "why": "The carried log is the piece", "media": [{"path": "/srv/games/korpi-work/evidence/example/controls-B.jpg", "caption": "A log on the shoulder, its ghost on the wall"}]}
     ],
     "recommend": "Carry and set"},
    {"title": "Anything else about the home?",
     "media": [{"path": "/srv/games/korpi-work/evidence/example/home.png", "caption": "The home from the path"}]}
  ]
}
```

Each question has a `title`, and may have `question` (a line of context),
`media` (shown full width), `options` (`name`, `why`, `media` shown as small
pictures he taps to open and mark) and `recommend` (an option's name, or starting
with it). A question without options is answered in words. He taps a pick or
writes per question, or leaves it (skipped), and sends once: **Send answer · n of N**
sends what he has, **Rest as recommended** (**LGTM the rest** on the web page) gives every untouched question its
recommendation and sends. Marks and a word on the whole round work as on any
ask. `show` prints each question with his pick, words or `skipped`;
`--json` has `answer.answers` keyed `q1`, `q2`, ... (`{"pick", "comment"}`, absent
when skipped).

The next round is `desk ask --round KQ80 --file round4.json`. A question follows
up the previous round's question with the same title, or the one its `"was":
"q2"` names; the page shows his earlier answer on it and whether it was revised,
and marks the others New.

## Hands jobs

A hands ask (`--kind hands`) is work only WisQi's hands can do, on his laptop:
a MetaTailor fit, a Blender piece. It names a job folder under the work folder
holding `in/` (what he downloads), `out/` (where he uploads) and whatever the
project's check reads:

```sh
desk ask --kind hands --bead korpi-example --folder /srv/games/korpi-work/handoff/korpi-example --title "Fit the hood on Ahti" --question "Over the tunic, falling to the shoulder blades." --media /srv/games/korpi-work/handoff/korpi-example/in/reference.png
```

The page links `in/` and `out/` in CHROTE Files and the project's guide. His
**Done** runs the project's check on the folder and shows its result on the
ask. A pass answers the ask and reopens the Bead, with the check's summary in
the Bead comment. A fail keeps the ask open with each reason, so he fixes,
uploads and presses Done again. **Can't do this** sends it back with his words
and also reopens the Bead. `desk done KQ90` runs the check from the shell as
Done does; `show` prints the check's result. Set the Bead to blocked while the
job is out.

## Completion notices

A Completion notice (`--kind completion`) tells him how the work on a root Bead
ended: `finished`, `failed` or `blocked` (its objective cannot be reached for
now). Its lead posts it, with what came of the work, what shows it and what the
work taught:

```sh
desk ask --kind completion --bead korpi-example --ending finished --title "The hut keeps the rain out" --outcome "Rain stops at the walls and the roof." --evidence "The 14 weather tests pass; walked it in a storm." --retro "The roof was fitted twice; its size now comes from one place." --media /srv/games/korpi-work/evidence/example/rain.png --caption "Inside the hut in a storm"
```

It asks nothing, so it has no options or recommendation and never sets
`needs-wisqi`; a question is an ask of its own. He answers it in one of two ways:

- **Close work**, with a word or without. The word is kept on the Bead and in the
  brain, and is not an instruction. The notice is then closed for good. If
  the work goes on later, its next notice is a new one, which names this one
  (`follows` in `--json`).
- **Send back**, with words or marks on its pictures, for work that is not done.
  The next notice is a round of this one.

When blocked work can go on, its lead withdraws the open notice and posts the
next one as its round, saying the ending anew. A Bead has one notice at a time,
and only he closes it: `desk close` refuses. Close work does not close the
Bead. The desk itself ends no session: in the Desk app, Close work first shows
which of the sessions started for the work would end, and has Ahjo Swarm end
those once the desk has closed the notice (`ahjo issue end-work`). On the web
page it only closes the notice.

## Answers in the brain

When he answers a round, the desk writes the ask's page into the brain as text
and commits it (only that page): `evidence/desk/<project>/desk-<project>-<id>.md`,
slug `desk-korpi-kq69`, `origin: desk`. It holds every answered round, latest
first: the question, each media path with its caption, the options, the
recommendation, his answer and comment, his marks with their quoted context,
and the conversation. Media files never go in. The page is rewritten on each
answer, so edit the ask, not the page; a lead's own reading of an answer is a
short note of its own that links `[[desk-korpi-kq69]]`. Pages are queued with the
Bead comments and retried with them; `desk record KQ69` or `desk record --answered`
(re)writes them. The desk's `brain` settings name the `folder`; without them no
pages are written.

A project with a brain of its own names it there too:
`root` (its folder, so those answers never go to the company brain), `commit`
(the command that commits its pages, `brain commit` by default) and `fields`
(extra front matter its pages need, such as `explicit = true`).

What must not reach the brain (a project's balances, say) goes in the file
that the brain settings name as `redact`: one regular expression a
line, `#` for comments. Every match becomes `[redacted]` on each rewrite, so
add the line, then `desk record <id>`. Keep the file as private as the
answers.

## Documents to mark up

`--text FILE` posts a Markdown document for WisQi to read and mark like a paper
he is grading. The whole text is kept in the round, so later edits to the file
do not move his marks. A text ask can carry media too; in a `--file` payload,
`"text": "docs/VISION.md"` names the file (relative to where `desk` runs).

```sh
desk ask --bead korpi-example --kind look --title "Is this the game?" --text docs/VISION.md
desk ask --round KQ7 --title "Revised after your marks" --text docs/VISION.md
```

He taps a sentence (or narrows it to a phrase, or widens it to the paragraph)
or drags across words, then ticks it, cuts it, rewrites it or writes a note
beside it. Tapping marked words opens that mark with **Remove mark** (Delete on a
keyboard); a tick, cut or rewrite on the same words replaces the one there, and
a note sits beside it. His verdict is Move on or Another round (`accept` and `send back`
in `--json`), with an optional word at the bottom; marks alone are enough to
send a page back. `show` and export print the verdict in those words, then
each mark in reading order with its line, its exact quote and what he wrote:

```text
WisQi: another round — "Sharper, please."
Document: VISION.md (/srv/games/korpi/docs/VISION.md), 120 lines as posted this round; --json has the text.
#1 line 21 strike: "A player skips most dialogue."
#2 line 34 note: "Freedom like the Witcher: fight, explore, love." — "Freedom is the forest, not a map."
#3 line 37 rewrite: "Finnish names and concepts" → "Finnish names, short enough for anyone to say"
#4 line 41 tick: "Things are made for what the game does with them."
```

A tick means *this is right; keep it*. `--json` adds each mark's `start`/`end`
character offsets into `doc.text` and 40 characters of context either side.
The next round's page shows what changed since the round he marked, with his
earlier marks faded on it and whether each marked passage changed.

Use rendered images for game-facing words. The desk keeps its own copy of
every file an ask shows, so the ask stays as it was posted. Local
HTML packages are embedded in a sandbox and may use sibling images, styles,
classic scripts and fonts; data a script would `fetch`, and `type="module"`
scripts, must be inline, as the sandbox blocks them. One exception: Ahjo Desk
plays only H.264 in MP4 and phones play no WebM, so
`desk ask` makes an H.264 copy of any other clip (a Playwright WebM, say) and
posts both, leaving your folder as it was. Where `ffprobe` or `ffmpeg`
cannot run, it posts the clip alone and says that it may not play everywhere; a
clip they cannot read or convert stops the post.

`desk wait Q184 --timeout 60` waits for an answer. `desk list --bead aqg-example`
finds existing asks. `desk withdraw Q184` retires a superseded question.
He can drop an open ask quietly, with a word or without: its status becomes
`dropped`, it carries no answer, so no session is
told and no Bead comment is written. `desk list --dropped` lists them for their
lead or Athena, which tidies up what the ask left and ends it with `close` or
`withdraw`; `desk wait` on a dropped ask stops and says so.
`desk export Q184` produces clean Markdown to paste into another session;
`--open` and `--since <ISO timestamp>` select batches. The browser's **Copy for
an agent** uses the same export. `desk --help` lists the commands.

Answers are saved before the response is acknowledged. Bead comments and
`needs-wisqi` updates run through a durable retry queue. `desk sync` retries it
immediately. Otherwise the desk waits longer after each failure, from ten
seconds to six hours, and after the seventh stops until `desk sync`. Multiple
open asks on one Bead retain its label until all are answered or retired.
While an ask is open its Bead also carries `ask-<id>` (`ask-AH153`), and
`notice-<id>` while a Completion notice is, so Ahjo Swarm can name what is open
on a Bead without reading the desk. `needs-wisqi` alone may have been set by hand.
Closing an ask does not close its Bead.
