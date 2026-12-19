-- What the index was made of: a page, by its path in the brain. Another kind
-- of item may lie elsewhere. A number is never given twice.
DROP TABLE IF EXISTS item;
CREATE TABLE item (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  kind TEXT NOT NULL,
  place TEXT NOT NULL UNIQUE,
  stamp TEXT NOT NULL,
  is_archived INTEGER NOT NULL
);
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
CREATE VIRTUAL TABLE page_word USING fts5vocab(page, row);
CREATE VIRTUAL TABLE old_page_word USING fts5vocab(old_page, row);
