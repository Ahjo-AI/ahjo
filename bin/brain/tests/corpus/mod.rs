//! A made-up brain of every kind of page and every mistake, and the policy
//! that asks of it what the program before this one had built in.

use std::path::Path;

pub const POLICY: &str = r#"
inbox = "knowledge/_inbox"
ignore = ["knowledge/maps"]
facets = "knowledge/FACETS.md"
entities = ["person", "organization", "project", "product", "system", "place", "concept"]
summaries = true
map = "topic"
host_links = ["/srv", "/home"]
volatile = ['''(?:~|/home/[^/\s]+)/\.(?:codex/sessions|claude/projects)/[^\s)`>"'\]]+''']

[kinds.topic]
folder = "knowledge/{subject}"
template = '## Open questions'
[kinds.research]
record = true
folder = "knowledge/{subject}"
[kinds.note]
folder = "knowledge/{subject}"
[kinds.user-note]
record = true
home = "evidence"
[kinds.source]
record = true
home = "evidence"
source = true
folder = "evidence/sources/{subject}"

[collections.knowledge]
entry = "topic"
[collections.evidence]
records = true
[collections.projects]
only = "project-{folder}.md"
kind = "topic"
[collections.self]
default_kind = "self"
loose = true

[origins]
desk = "evidence"

[retired]
"self/grilling" = "original records go in evidence/"
"#;

/// Pages with nothing wrong in them, by path.
pub const GOOD: &[(&str, &str)] = &[
    (
        "knowledge/FACETS.md",
        "# Facets\n\n- `craft`: making things\n- `water`: boats and rivers\n",
    ),
    ("knowledge/maps/craft.md", "# Old map\n\n[[gone]]\n"),
    (
        "knowledge/boats/boats.md",
        "---\nkind: topic\nsummary: \"Boats: built slow, \\\"true\\\" [always]\"\n\
         facets: [water, craft]\naliases: [\"small craft\", \"one, two\"]\n---\n\
         # Building boats\n\nSee [[hull]], [the keel](keel.md) and [the study](study/README.md).\n\n\
         <!-- expires: 2099-01-01 -->\nOak is cheap for now.\n\n\
         ```toml\n[[steps]]\n```\nInline `[[template]]` is code; [far](https://far.example/x.md).\n",
    ),
    (
        "knowledge/boats/hull.md",
        "---\nkind: note\nsummary: 'A hull''s shape'\nupdated: 2026-01-01\n---\n\
         # Hull\n\nRound, as in [[boats#Oak|the boats page]].\n",
    ),
    (
        "knowledge/boats/keel.md",
        "---\r\nkind: research\r\nsummary: Keels compared\r\n---\r\n# Keel\r\n\r\nBack to [[boats]].\r\n",
    ),
    (
        "knowledge/boats/study/README.md",
        "---\nkind: research\nsummary: \"A study of boats\"\n---\n\
         # Study\n\nIts [part](part.md), and [up](../boats.md).\n",
    ),
    (
        "knowledge/boats/study/part.md",
        "---\nkind: research\nsummary: \"Part\"\n---\n# Part\n\nBack to [the study](README.md).\n",
    ),
    (
        "knowledge/crew/crew.md",
        "---\nkind: topic\nsummary: \"Who sails\"\nfacets: [craft]\n---\n# Crew\n",
    ),
    (
        "knowledge/crew/ada.md",
        "---\nkind: note\nsummary: \"Ada, who steers\"\naliases: [\"Ada L\", \"the helm\"]\n\
         entity: person\npart_of: [\"[[River Yard Oy]]\"]\n---\n# Ada Lark\n\nSteers [[boats]].\n",
    ),
    (
        "knowledge/crew/yard.md",
        "---\nkind: note\nsummary: \"The yard\"\naliases: [\"River Yard Oy\"]\nentity: organization\n\
         ---\n# River Yard\n",
    ),
    (
        "knowledge/crew/ada-l.md",
        "---\nkind: note\nsummary: \"A boat named for her\"\nentity: product\n---\n# Ada L\n",
    ),
    (
        "knowledge/crew/old-way.md",
        "---\nkind: note\nsummary: \"The old way\"\n---\n# Old way\n",
    ),
    (
        "knowledge/crew/new-way.md",
        "---\nkind: note\nsummary: \"The new way\"\nsupersedes: [\"[[old-way]]\"]\n\
         about: [\"[[ada]]\"]\n---\n# New way\n\nAsk [[ada]].\n",
    ),
    (
        "evidence/sources/crew/log.md",
        "---\nkind: source\nsummary: \"A ship's log\"\nsupports: [\"[[new-way]]\"]\n---\n# Log\n",
    ),
    (
        "evidence/notes/said.md",
        "---\nkind: user-note\nsummary: \"Said on deck\"\n---\n# Said\n\n[then](/srv/no-such-place/x.md)\n",
    ),
    (
        "projects/raft/project-raft.md",
        "---\nkind: topic\nsummary: \"The raft\"\nfacets: [water]\n---\n# Raft\n\nUses [[boats]].\n",
    ),
    (
        "projects/raft/docs/project-raft.md",
        "# Not a page [[gone]]\n",
    ),
    (
        "self/habits/style.md",
        "# Style\n\nPlain words, as in [[boats]].\n",
    ),
    ("knowledge/_inbox/idea.md", "# Idea\n\nSee [[not-yet]].\n"),
    (
        "knowledge/_inbox/somebody.md",
        "---\nkind: note\nsummary: \"Unplaced\"\nentity: person\n---\n# Somebody\n",
    ),
    (
        "expired/knowledge/crew/rope.md",
        "---\nkind: note\nsummary: \"Rope prices\"\nexpires: 2024-02-28\nexpired_on: 2024-02-29\n\
         expired_from: knowledge/crew/rope.md\n---\n# Rope\n\nThen [[long-gone]] and [[crew]].\n",
    ),
    (".hidden/secret.md", "# Hidden [[gone]]\n"),
    ("loose/outside.md", "# In no collection [[gone]]\n"),
];

/// Pages with something wrong, by path.
pub const BAD: &[(&str, &str)] = &[
    (
        "knowledge/boats/colon.md",
        "---\nkind: note\nsummary: a: b\nfacets: [craft, nope]\n---\n# C\n\n[[other]]\n",
    ),
    (
        "knowledge/boats/todo.md",
        "---\nkind: note\nsummary: \"TODO one-line summary\"\n---\n# T\n",
    ),
    (
        "knowledge/boats/open.md",
        "---\nkind: note\nsummary: \"Open\"\n# Never closed\n",
    ),
    (
        "knowledge/boats/unread.md",
        "---\nkind: note\nsummary: \"Half\nodd line\n---\n# U\n",
    ),
    (
        "knowledge/boats/nokind.md",
        "---\nsummary: \"No kind\"\n---\n# N\n",
    ),
    (
        "knowledge/boats/stray-source.md",
        "---\nkind: source\nsummary: \"S\"\n---\n# S\n",
    ),
    (
        "knowledge/boats/desk-q1.md",
        "---\nkind: note\nsummary: \"Q\"\norigin: desk\n---\n# Q1\n",
    ),
    (
        "knowledge/boats/hosted.md",
        "---\nkind: note\nsummary: \"H\"\n---\n# H\n\n[gone](/srv/no-such-place/C.md), [home](</home/no-such-place/a b.md>), \
      [again](/srv/no-such-place/C.md:12), `[code](/srv/no-such-place/in-code.md)`\n",
    ),
    (
        "knowledge/boats/overdue.md",
        "---\nkind: note\nsummary: \"Due\"\nexpires: 2024-02-29\n---\n# D\n\n<!-- expires: 2024-02-28 -->\nOld.\n",
    ),
    (
        "knowledge/boats/baddate.md",
        "---\nkind: note\nsummary: \"Bad\"\nexpires: 30d\n---\n# B\n\n<!-- expires: 2023-02-29 -->\nWhat.\n",
    ),
    (
        "knowledge/twins/hull.md",
        "---\nkind: note\nsummary: \"Another hull\"\n---\n# Hull two\n",
    ),
    (
        "knowledge/odd/odd.md",
        "---\nkind: note\nsummary: \"Odd\"\n---\n# Odd\n",
    ),
    ("evidence/notes/quiet.md", "---\nkind: note\n---\n# Quiet\n"),
    (
        "evidence/notes/claims.md",
        "---\nkind: source\nsummary: \"C\"\nentity: person\n---\n# C\n",
    ),
    ("self/grilling/one.md", "# One\n"),
    (
        "self/habits/unreadable.md",
        "---\nsummary: A: b\n---\n# U\n",
    ),
    (
        "projects/skiff/project-skiff.md",
        "---\nkind: note\nsummary: \"Skiff\"\n---\n# Skiff\n",
    ),
    (
        "projects/skiff/plans.md",
        "---\nkind: topic\nsummary: \"P\"\n---\n# P\n",
    ),
    (
        "knowledge/crew/typo.md",
        "---\nkind: note\nsummary: \"T\"\nentity: persn\n---\n# Typo\n",
    ),
    (
        "knowledge/crew/empty.md",
        "---\nkind: note\nsummary: \"E\"\nentity: \"\"\n---\n# Empty\n",
    ),
    (
        "knowledge/crew/listed.md",
        "---\nkind: note\nsummary: \"L\"\nentity: [person]\n---\n# Listed\n",
    ),
    (
        "knowledge/crew/report.md",
        "---\nkind: research\nsummary: \"R\"\nentity: concept\n---\n# R\n",
    ),
    (
        "knowledge/crew/ada-two.md",
        "---\nkind: note\nsummary: \"Ada again\"\nentity: person\n---\n# Ada Lark\n",
    ),
    (
        "knowledge/crew/alias-a.md",
        "---\nkind: note\nsummary: \"A\"\naliases: [\"shared name\"]\n---\n# A\n",
    ),
    (
        "knowledge/crew/alias-b.md",
        "---\nkind: note\nsummary: \"B\"\naliases: [\"shared name\"]\n---\n# B\n",
    ),
    (
        "knowledge/crew/r-type.md",
        "---\nkind: note\nsummary: \"r\"\nsuperseeds: [\"[[old-way]]\"]\n---\n# r\n",
    ),
    (
        "knowledge/crew/r-target.md",
        "---\nkind: note\nsummary: \"r\"\nderived_from: [\"[[no-such-page]]\"]\n---\n# r\n",
    ),
    (
        "knowledge/crew/r-ambiguous.md",
        "---\nkind: note\nsummary: \"r\"\nderived_from: [\"[[shared name]]\"]\n---\n# r\n",
    ),
    (
        "knowledge/crew/r-about.md",
        "---\nkind: note\nsummary: \"r\"\nabout: [\"[[crew]]\"]\n---\n# r\n",
    ),
    (
        "knowledge/crew/r-supports.md",
        "---\nkind: note\nsummary: \"r\"\nsupports: [\"[[crew]]\"]\n---\n# r\n",
    ),
    (
        "knowledge/crew/r-supersedes.md",
        "---\nkind: note\nsummary: \"r\"\nsupersedes: [\"[[log]]\"]\n---\n# r\n",
    ),
    (
        "knowledge/crew/r-same.md",
        "---\nkind: note\nsummary: \"r\"\nsame_as: [\"[[ada]]\"]\n---\n# r\n",
    ),
    (
        "knowledge/crew/r-sametype.md",
        "---\nkind: note\nsummary: \"r\"\nentity: place\nsame_as: [\"[[ada]]\"]\n---\n# r place\n",
    ),
    (
        "knowledge/crew/r-twice.md",
        "---\nkind: note\nsummary: \"r\"\nderived_from: [\"[[old-way]]\", \"[[old-way]]\"]\n---\n# r\n",
    ),
    (
        "knowledge/crew/r-self.md",
        "---\nkind: note\nsummary: \"r\"\nderived_from: [\"[[r-self]]\"]\n---\n# r\n",
    ),
    (
        "knowledge/crew/r-shape.md",
        "---\nkind: note\nsummary: \"r\"\nderived_from: [[old-way]]\n---\n# r\n",
    ),
    (
        "knowledge/crew/r-bare.md",
        "---\nkind: note\nsummary: \"r\"\nderived_from: old-way\n---\n# r\n",
    ),
    (
        "knowledge/crew/r-repeated.md",
        "---\nkind: note\nsummary: \"r\"\nderived_from: [\"[[old-way]]\"]\nderived_from: [\"[[crew]]\"]\n---\n# r\n",
    ),
    (
        "evidence/sources/crew/r-record.md",
        "---\nkind: source\nsummary: \"r\"\ncontradicts: [\"[[log]]\"]\n---\n# r\n",
    ),
];

pub fn write(root: &Path, pages: &[(&str, &str)]) {
    for (path, text) in pages {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
}
