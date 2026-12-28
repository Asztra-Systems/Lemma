-- What the model of a conversation can do, as its provider described it then, as JSON. Missing if it did not.
ALTER TABLE conversation ADD COLUMN traits TEXT;
-- Which results stand for a call that was not carried out. This is a table of its own because an earlier version of Lemma
-- can still be at work on the same file. It adds to an item exactly what that had before.
CREATE TABLE failure (
    conversation INTEGER NOT NULL,
    number INTEGER NOT NULL,
    PRIMARY KEY (conversation, number),
    FOREIGN KEY (conversation, number) REFERENCES item ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
-- The effort that a request asked for. Missing if it left that to the model, or if nobody wrote it down.
ALTER TABLE dispatch ADD COLUMN effort TEXT;
-- The model that has answered, as the provider says.
ALTER TABLE dispatch ADD COLUMN model TEXT;
-- Tokens that went into a cache. They are a part of input.
ALTER TABLE dispatch ADD COLUMN written INTEGER;
