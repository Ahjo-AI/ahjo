-- The desks of one server, their asks and every record of each. A desk's
-- changes are numbered 1, 2, 3... over all its asks: the number orders its
-- records, and a reader who has seen it up to one asks for what came after.

CREATE TABLE desk (
    id INTEGER PRIMARY KEY,
    key TEXT NOT NULL UNIQUE,
    prefix TEXT NOT NULL UNIQUE
) STRICT;

CREATE TABLE ask (
    id INTEGER PRIMARY KEY,
    desk INTEGER NOT NULL REFERENCES desk (id),
    number INTEGER NOT NULL,
    bead TEXT NOT NULL,
    UNIQUE (desk, number)
) STRICT;

-- kind: posted (a round, whose content it holds), answered, marked (all
-- the marks there then are), commented, taken (by another session),
-- checking (a hands job, which the user says is done), checked (what that
-- found), closed, withdrawn, dropped, or imported (an ask of the program
-- before Ahjo Desk, with all its rounds, at the last change it had there).
CREATE TABLE record (
    desk INTEGER NOT NULL REFERENCES desk (id),
    change INTEGER NOT NULL,
    ask INTEGER NOT NULL REFERENCES ask (id),
    round INTEGER NOT NULL,
    kind TEXT NOT NULL,
    at TEXT NOT NULL,
    content TEXT NOT NULL,
    PRIMARY KEY (desk, change)
) STRICT;

-- A desk brought from the program before Ahjo Desk: the SHA-256 of its file,
-- what its next ask was to be numbered and what its last change was, and
-- what the file holds besides asks.
CREATE TABLE imported (
    desk INTEGER PRIMARY KEY REFERENCES desk (id),
    source TEXT NOT NULL,
    next INTEGER NOT NULL,
    change INTEGER NOT NULL,
    rest TEXT NOT NULL
) STRICT;

-- How far each reader has read a desk's changes. Not a record: a reader who
-- loses its place only reads again.
CREATE TABLE reader (
    desk INTEGER NOT NULL REFERENCES desk (id),
    name TEXT NOT NULL,
    seen INTEGER NOT NULL,
    PRIMARY KEY (desk, name)
) STRICT;

-- What is still to be passed on of an ask: to its Bead ('bead'), with what
-- that is told, to the brain ('brain'), or to the session that asked
-- ('session'), which a Desk app tells, not the server. Not a record: it goes
-- once it has arrived. due: when to try it, in milliseconds since 1970;
-- without, it is parked. asked: how often somebody asked for another try.
-- Of a 'session' one, due says who may tell it: 0, any app, as the session has
-- not heard; a time to come, the app that holds it until then; one that is
-- past (1 when its app said so), nobody without the user's word, as the session
-- may have heard. asked counts how often it was taken, and with id is the claim
-- of the app that took it last.
CREATE TABLE delivery (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ask INTEGER NOT NULL REFERENCES ask (id),
    target TEXT NOT NULL,
    change INTEGER NOT NULL,
    text TEXT NOT NULL DEFAULT '',
    reopen INTEGER NOT NULL DEFAULT 0,
    tries INTEGER NOT NULL DEFAULT 0,
    due INTEGER DEFAULT 0,
    asked INTEGER NOT NULL DEFAULT 0,
    why TEXT NOT NULL DEFAULT ''
) STRICT;

CREATE INDEX delivery_by_ask ON delivery (ask);
CREATE INDEX ask_by_bead ON ask (bead);
CREATE INDEX answers ON record (at) WHERE kind = 'answered';
CREATE INDEX record_by_ask ON record (ask, change);
CREATE UNIQUE INDEX round_posted_once ON record (ask, round) WHERE kind = 'posted';

CREATE TRIGGER ask_kept BEFORE UPDATE ON ask
BEGIN SELECT RAISE (ABORT, 'an ask is never changed'); END;
CREATE TRIGGER ask_never_deleted BEFORE DELETE ON ask
BEGIN SELECT RAISE (ABORT, 'an ask is never deleted'); END;
CREATE TRIGGER record_kept BEFORE UPDATE ON record
BEGIN SELECT RAISE (ABORT, 'a record is never changed'); END;
CREATE TRIGGER record_never_deleted BEFORE DELETE ON record
BEGIN SELECT RAISE (ABORT, 'a record is never deleted'); END;

-- INSERT OR REPLACE deletes the row in its way without the triggers above.
CREATE TRIGGER ask_not_replaced BEFORE INSERT ON ask
WHEN EXISTS (SELECT 1 FROM ask WHERE id = NEW.id OR (desk = NEW.desk AND number = NEW.number))
BEGIN SELECT RAISE (ABORT, 'an ask is never replaced'); END;
CREATE TRIGGER record_not_replaced BEFORE INSERT ON record
WHEN EXISTS (
    SELECT 1 FROM record
    WHERE rowid = NEW.rowid
        OR (desk = NEW.desk AND change = NEW.change)
        OR (NEW.kind = 'posted' AND kind = 'posted' AND ask = NEW.ask AND round = NEW.round)
)
BEGIN SELECT RAISE (ABORT, 'a record is never replaced'); END;
