-- What stays of a deleted conversation: requests that may still cost something, and nothing about what was asked.
CREATE TABLE remnant (
    submission TEXT NOT NULL,
    number INTEGER NOT NULL,
    payer TEXT NOT NULL,
    sent INTEGER NOT NULL,
    reserved INTEGER,
    PRIMARY KEY (submission, number)
) STRICT, WITHOUT ROWID;
