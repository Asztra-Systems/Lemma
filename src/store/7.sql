-- A run that helps another one with its question. It has a conversation of its own, which no list shows. What it uses counts
-- for the other one.
CREATE TABLE helper (
    run INTEGER PRIMARY KEY REFERENCES run ON DELETE CASCADE,
    lead INTEGER NOT NULL REFERENCES run ON DELETE CASCADE,
    conversation INTEGER NOT NULL REFERENCES conversation ON DELETE CASCADE,
    number INTEGER NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('explorer', 'solver', 'reviewer')),
    -- What it was asked to do, as a person gets to see it.
    task TEXT NOT NULL,
    -- What it may use besides its own work, as JSON.
    grants TEXT NOT NULL,
    -- How many additions the question had by then.
    revision INTEGER NOT NULL,
    -- The answer that it was to look at: the first and the last item of it, and the SHA-256 of its text.
    first INTEGER,
    last INTEGER,
    hash TEXT,
    -- When it has come to its end, and when the other one got to know what came of it.
    ended INTEGER,
    told INTEGER,
    UNIQUE (lead, number)
) STRICT;
CREATE INDEX helper_conversation ON helper (conversation);
-- One at a time, and nobody helps a helper.
CREATE UNIQUE INDEX helper_slot ON helper (lead) WHERE ended IS NULL;
CREATE TRIGGER helper_depth BEFORE INSERT ON helper WHEN EXISTS (SELECT 1 FROM helper WHERE run = NEW.lead) BEGIN
    SELECT RAISE(ABORT, 'depth');
END;
CREATE TRIGGER helper_ends AFTER UPDATE OF status ON run WHEN NEW.status = 'finished' BEGIN
    UPDATE helper SET ended = coalesce(NEW.seen, NEW.created) WHERE run = NEW.key AND ended IS NULL;
END;
-- Nobody could find its conversation any more.
CREATE TRIGGER helper_gone AFTER DELETE ON helper BEGIN
    DELETE FROM conversation WHERE key = OLD.conversation
        AND NOT EXISTS (SELECT 1 FROM helper WHERE conversation = OLD.conversation);
END;

-- What a helper has found wrong with an answer. It stays until something has come of it.
CREATE TABLE objection (
    helper INTEGER NOT NULL REFERENCES helper ON DELETE CASCADE,
    number INTEGER NOT NULL,
    body TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'open'
        CHECK (state IN ('open', 'repair', 'examined', 'resolved', 'superseded', 'inconclusive')),
    -- What was said about it last. Nobody has checked that.
    how TEXT,
    PRIMARY KEY (helper, number)
) STRICT, WITHOUT ROWID;
