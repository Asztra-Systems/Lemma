-- Additions to a question that is being worked on.
CREATE TABLE amendment (
    key INTEGER PRIMARY KEY,
    run INTEGER NOT NULL REFERENCES run ON DELETE CASCADE,
    body TEXT NOT NULL,
    -- The first request that contains it.
    dispatch INTEGER
) STRICT;
CREATE INDEX amendment_run ON amendment (run);

-- What has come of the commands that a host has named, so that a repeated one changes nothing.
CREATE TABLE command (
    id TEXT PRIMARY KEY,
    run INTEGER NOT NULL REFERENCES run ON DELETE CASCADE,
    request TEXT NOT NULL,
    outcome TEXT NOT NULL
) STRICT, WITHOUT ROWID;
CREATE INDEX command_run ON command (run);

-- Permission to go on while nobody is there. It is for one run, and an addition to the question ends it.
CREATE TABLE consent (
    run INTEGER PRIMARY KEY REFERENCES run ON DELETE CASCADE,
    expires INTEGER NOT NULL
) STRICT;

-- Amounts of money in the smallest unit that a price uses. Nothing sets a limit yet.
ALTER TABLE run ADD COLUMN cap INTEGER;
ALTER TABLE dispatch ADD COLUMN reserved INTEGER;
ALTER TABLE dispatch ADD COLUMN cost INTEGER;
