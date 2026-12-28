-- What the next request contains: the history from this item on, or all of it. The history itself never gets shorter.
ALTER TABLE conversation ADD COLUMN window INTEGER NOT NULL DEFAULT 0;
-- How many tokens the provider has counted from there up to and including the item with the second number.
ALTER TABLE conversation ADD COLUMN tokens INTEGER NOT NULL DEFAULT 0;
ALTER TABLE conversation ADD COLUMN counted INTEGER NOT NULL DEFAULT 0;
-- What the model wants to remember. Nobody has checked any of it.
ALTER TABLE conversation ADD COLUMN notes TEXT NOT NULL DEFAULT '';
-- The numbers of the additions to a question that nobody has dealt with, as JSON.
ALTER TABLE conversation ADD COLUMN open TEXT NOT NULL DEFAULT '[]';
-- The day of the prices that a limit relied on.
ALTER TABLE dispatch ADD COLUMN prices TEXT;
-- What a provider has counted before counts here as well. Its answer is not among the items of a request, so the answer
-- counts twice, which is never too little.
UPDATE conversation SET (tokens, counted) = (
    SELECT input + output, dispatch.items FROM dispatch JOIN run ON run.key = dispatch.run
    WHERE run.conversation = conversation.key AND state = 'answered' AND input IS NOT NULL AND output IS NOT NULL
    ORDER BY run.key DESC, number DESC LIMIT 1
) WHERE EXISTS (
    SELECT 1 FROM dispatch JOIN run ON run.key = dispatch.run
    WHERE run.conversation = conversation.key AND state = 'answered' AND input IS NOT NULL AND output IS NOT NULL
);
