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
-- found), closed, withdrawn or dropped.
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

-- How far each reader has read a desk's changes. Not a record: a reader who
-- loses its place only reads again.
CREATE TABLE reader (
    desk INTEGER NOT NULL REFERENCES desk (id),
    name TEXT NOT NULL,
    seen INTEGER NOT NULL,
    PRIMARY KEY (desk, name)
) STRICT;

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
