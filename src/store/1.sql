-- Which application the file belongs to, such as cli or host-exposition.
CREATE TABLE scope (name TEXT NOT NULL) STRICT;

-- Keys are never used again, so whoever still has one that is gone finds nothing.
CREATE TABLE conversation (
    key INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    -- Names an account or key without saying anything about it. It never changes, and neither does the model.
    payer TEXT NOT NULL,
    auth TEXT,
    provider TEXT NOT NULL,
    model TEXT NOT NULL,
    label TEXT NOT NULL,
    effort TEXT,
    title TEXT NOT NULL,
    created INTEGER NOT NULL,
    updated INTEGER NOT NULL,
    revision INTEGER NOT NULL DEFAULT 0,
    items INTEGER NOT NULL DEFAULT 0,
    unanswered INTEGER NOT NULL DEFAULT 0,
    persisting INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX conversation_updated ON conversation (updated);

-- What the provider gets to see, in order. Nothing of it changes once it is here.
CREATE TABLE item (
    conversation INTEGER NOT NULL REFERENCES conversation ON DELETE CASCADE,
    number INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('user', 'guidance', 'offer', 'model', 'result')),
    call TEXT,
    body TEXT NOT NULL,
    PRIMARY KEY (conversation, number)
) STRICT, WITHOUT ROWID;

-- All times are milliseconds since 1970.
CREATE TABLE run (
    key INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    conversation INTEGER NOT NULL REFERENCES conversation ON DELETE CASCADE,
    -- The name that whoever asked has given to the question, and everything they asked for besides the prompt.
    submission TEXT NOT NULL UNIQUE,
    request TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('held', 'queued', 'active', 'paused', 'finished')),
    reason TEXT,
    code TEXT,
    detail TEXT,
    evidence TEXT,
    -- Every new owner gets the next number, and then nothing counts any more that an earlier one does.
    generation INTEGER NOT NULL DEFAULT 0,
    stopping INTEGER NOT NULL DEFAULT 0,
    persist INTEGER NOT NULL,
    max_requests INTEGER NOT NULL,
    max_time INTEGER,
    deadline INTEGER,
    -- The latest time that the run has known. It never goes back, whatever the clock does.
    seen INTEGER,
    active INTEGER NOT NULL DEFAULT 0,
    -- What the decision loop needs to go on, as JSON.
    work TEXT,
    amendments INTEGER NOT NULL DEFAULT 0,
    checks INTEGER NOT NULL DEFAULT 0,
    attempts INTEGER NOT NULL DEFAULT 0,
    seq INTEGER NOT NULL DEFAULT 0,
    created INTEGER NOT NULL,
    -- Comes last, because it can be long and everything before it can be read without it.
    prompt TEXT NOT NULL
) STRICT;
CREATE INDEX run_conversation ON run (conversation);
CREATE INDEX run_unfinished ON run (conversation) WHERE status <> 'finished';

-- Everything that was sent, or may have been.
CREATE TABLE dispatch (
    run INTEGER NOT NULL REFERENCES run ON DELETE CASCADE,
    number INTEGER NOT NULL,
    attempt INTEGER NOT NULL,
    -- The request contained this many items of the conversation.
    items INTEGER NOT NULL,
    -- 'sent' until somebody knows better: this is written before the request can leave.
    state TEXT NOT NULL CHECK (state IN ('sent', 'answered', 'rejected', 'unsent', 'unknown')),
    trace TEXT,
    -- Tokens. Missing means that nobody knows, and never none. Cached is a part of input and reasoning of output.
    input INTEGER,
    cached INTEGER,
    output INTEGER,
    reasoning INTEGER,
    sent INTEGER NOT NULL,
    settled INTEGER,
    PRIMARY KEY (run, number)
) STRICT, WITHOUT ROWID;

-- What a person or a host gets to see. It never contains anything that is only meant for the provider.
CREATE TABLE event (
    run INTEGER NOT NULL REFERENCES run ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    body TEXT NOT NULL,
    PRIMARY KEY (run, seq)
) STRICT, WITHOUT ROWID;
