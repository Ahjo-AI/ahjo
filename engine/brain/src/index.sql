-- What the index was made of: a page, by its path in the brain. Another kind
-- of item may lie elsewhere. A number is never given twice.
DROP TABLE IF EXISTS item;
CREATE TABLE item (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  kind TEXT NOT NULL,
  place TEXT NOT NULL UNIQUE,
  stamp TEXT NOT NULL,
  is_archived INTEGER NOT NULL,
  -- What the page says of itself, as JSON.
  front TEXT NOT NULL,
  -- The number of the last change to that, or to what its links mean. Each
  -- change has a number of its own, higher than those before it.
  change INTEGER NOT NULL
);
CREATE INDEX item_change ON item (change);
-- The pages that are no items: those that are gone, for who read them earlier,
-- and those that are there and do not read.
DROP TABLE IF EXISTS gone;
DROP TABLE IF EXISTS absent;
CREATE TABLE absent (
  place TEXT PRIMARY KEY,
  is_there INTEGER NOT NULL,
  change INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX absent_change ON absent (change);
-- Names this index: another's changes have nothing to do with its own.
DROP TABLE IF EXISTS identity;
CREATE TABLE identity (id TEXT NOT NULL);
INSERT INTO identity (id) VALUES (lower(hex(randomblob(16))));
-- The policy that every `front` was read with; no row while they differ.
DROP TABLE IF EXISTS made;
CREATE TABLE made (policy TEXT NOT NULL);
DROP TABLE IF EXISTS page_word;
DROP TABLE IF EXISTS old_page_word;
DROP TABLE IF EXISTS page;
DROP TABLE IF EXISTS section;
DROP TABLE IF EXISTS old_page;
DROP TABLE IF EXISTS old_section;
CREATE VIRTUAL TABLE page USING fts5(title, aliases, summary, body, tokenize = 'porter unicode61');
CREATE VIRTUAL TABLE section USING fts5(title, aliases, summary, body, name UNINDEXED, tokenize = 'porter unicode61');
CREATE VIRTUAL TABLE old_page USING fts5(title, aliases, summary, body, tokenize = 'porter unicode61');
CREATE VIRTUAL TABLE old_section USING fts5(title, aliases, summary, body, name UNINDEXED, tokenize = 'porter unicode61');
-- A page that is taken out is gone from the file at once, not only from what is
-- found: these rows and `PRAGMA secure_delete` see to that.
INSERT INTO page (page, rank) VALUES ('secure-delete', 1);
INSERT INTO section (section, rank) VALUES ('secure-delete', 1);
INSERT INTO old_page (old_page, rank) VALUES ('secure-delete', 1);
INSERT INTO old_section (old_section, rank) VALUES ('secure-delete', 1);
CREATE VIRTUAL TABLE page_word USING fts5vocab(page, row);
CREATE VIRTUAL TABLE old_page_word USING fts5vocab(old_page, row);
-- The words of `page_word` and of `old_page_word` at some moment, where
-- reading those takes long: one after the other, and for each where it ends
-- and in how many pages it is, as numbers of four bytes.
DROP TABLE IF EXISTS word;
CREATE TABLE word (
  is_archive INTEGER PRIMARY KEY,
  text TEXT NOT NULL,
  ends BLOB NOT NULL
);
