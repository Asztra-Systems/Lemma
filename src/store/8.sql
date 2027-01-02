-- Whether nobody counts the requests of a question. Then max_requests is only there for a process of an earlier version that
-- still has this file open.
ALTER TABLE run ADD COLUMN unlimited INTEGER NOT NULL DEFAULT 0;
-- What a model has looked at, by the result that it belongs to. An earlier version only reads the words of that.
CREATE TABLE picture (
    conversation INTEGER NOT NULL,
    number INTEGER NOT NULL,
    media TEXT NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    -- SHA-256, in hexadecimal.
    hash TEXT NOT NULL,
    data BLOB NOT NULL,
    PRIMARY KEY (conversation, number),
    FOREIGN KEY (conversation, number) REFERENCES item ON DELETE CASCADE
) STRICT;
