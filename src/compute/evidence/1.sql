-- Which application the file belongs to, as in the file with the conversations.
CREATE TABLE scope (name TEXT NOT NULL) STRICT;

-- The text of programs, once for each content.
CREATE TABLE program (hash TEXT PRIMARY KEY, text TEXT NOT NULL) STRICT, WITHOUT ROWID;

-- What was carried out in the sandbox, whatever has become of it.
CREATE TABLE job (
    key INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL,
    -- Where it belongs, in the words of another file. Conversations there can be deleted on their own.
    conversation TEXT,
    run TEXT,
    question INTEGER NOT NULL,
    -- How often the question had been changed by then.
    revision INTEGER NOT NULL,
    operation INTEGER NOT NULL,
    program TEXT REFERENCES program,
    -- What it was told, and what it ran with, as JSON.
    parameters TEXT NOT NULL,
    environment TEXT NOT NULL,
    began INTEGER NOT NULL,
    -- 'open' until somebody knows better: this is written before it begins.
    outcome TEXT NOT NULL DEFAULT 'open',
    code TEXT,
    ms INTEGER,
    cpu_ms INTEGER,
    memory INTEGER,
    -- What its reader got to see, as JSON.
    printed TEXT
) STRICT;
CREATE INDEX job_conversation ON job (conversation);

-- One thing that is kept. Its bytes are in a file with the name of their hash, and several of these can have the same.
CREATE TABLE artifact (
    key INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    hash TEXT NOT NULL,
    bytes INTEGER NOT NULL CHECK (bytes >= 0),
    name TEXT NOT NULL,
    role TEXT NOT NULL,
    -- What has made it. Missing if somebody has brought it.
    job INTEGER REFERENCES job,
    created INTEGER NOT NULL,
    -- Since when only this record is left of it.
    gone INTEGER
) STRICT;
CREATE INDEX artifact_hash ON artifact (hash);
CREATE INDEX artifact_job ON artifact (job);

-- What went into a job, and as what.
CREATE TABLE used (
    job INTEGER NOT NULL REFERENCES job,
    artifact INTEGER NOT NULL REFERENCES artifact,
    role TEXT NOT NULL,
    PRIMARY KEY (job, role, artifact)
) STRICT, WITHOUT ROWID;
CREATE INDEX used_artifact ON used (artifact);

-- What one of Lemma's own checkers has said about exactly these bytes. A claim holds for them and for nothing else.
CREATE TABLE verdict (
    key INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    job INTEGER NOT NULL REFERENCES job,
    -- 'checked': a certificate or witness. 'encoding': that one statement stands for another. 'formal': a proof of a statement.
    stage TEXT NOT NULL CHECK (stage IN ('checked', 'encoding', 'formal')),
    -- Checker, version, hashes of what ran and of what went in, as JSON with a fixed order. The same again is the same check.
    about TEXT NOT NULL,
    claim TEXT NOT NULL,
    -- What nobody has checked, as JSON.
    assumes TEXT NOT NULL,
    verdict TEXT NOT NULL CHECK (verdict IN ('accepted', 'rejected', 'inconclusive')),
    why TEXT,
    created INTEGER NOT NULL
) STRICT;
CREATE INDEX verdict_about ON verdict (about);
CREATE INDEX verdict_job ON verdict (job);

-- For which questions somebody has asked for it. Once a question has changed, somebody has to ask again.
CREATE TABLE applied (
    verdict INTEGER NOT NULL REFERENCES verdict,
    run TEXT NOT NULL,
    revision INTEGER NOT NULL,
    PRIMARY KEY (verdict, run, revision)
) STRICT, WITHOUT ROWID;
