-- Whether a conversation has anything in it that was said while nobody had allowed the web, or may have. For what is from
-- before, nobody knows. A provider that searches does not get to see such a conversation.
ALTER TABLE conversation ADD COLUMN sealed INTEGER NOT NULL DEFAULT 1;
-- How far a provider could look around in public for a request: off, cached or live. Missing if nobody wrote it down.
ALTER TABLE dispatch ADD COLUMN web TEXT;
-- How often it has, as JSON. What it has found is in the items.
ALTER TABLE dispatch ADD COLUMN looked TEXT;
-- A process of an earlier version can still have this file open. It writes nothing down about the web.
CREATE TRIGGER unsearched AFTER INSERT ON dispatch WHEN NEW.web IS NULL BEGIN
    UPDATE conversation SET sealed = 1 WHERE key = (SELECT conversation FROM run WHERE key = NEW.run);
END;
