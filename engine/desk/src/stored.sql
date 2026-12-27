-- The answers the user has stored and not sent, and what of them was shared.
-- They are the user's alone: nothing an agent reads is worked out from them.

-- One for each ask, overwritten when it is stored again: its id is then
-- another, and higher. content: the answer, and all the marks that go with it.
CREATE TABLE answer (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ask INTEGER NOT NULL UNIQUE REFERENCES ask (id),
    round INTEGER NOT NULL,
    at TEXT NOT NULL,
    content TEXT NOT NULL
) STRICT;

-- Stored answers shared together: sent to the agents that asked, and then
-- without a receiver, or discussed with one session. sent_at: when; none
-- while a Desk app is still to tell that session.
CREATE TABLE bundle (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    purpose TEXT NOT NULL CHECK (purpose IN ('send', 'discuss')),
    note TEXT NOT NULL,
    receiver TEXT,
    at TEXT NOT NULL,
    sent_at TEXT
) STRICT;

-- What was shared, as it was then.
CREATE TABLE bundle_round (
    bundle INTEGER NOT NULL REFERENCES bundle (id),
    ask INTEGER NOT NULL REFERENCES ask (id),
    round INTEGER NOT NULL,
    content TEXT NOT NULL,
    PRIMARY KEY (bundle, ask)
) STRICT;
