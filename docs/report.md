# What a report says

`lemma run --report FILE` writes one JSON object to a new file once the run has ended. Lemma creates the file before it
sends anything and never replaces one. If the run is killed, the file stays empty. This describes version 1. It may
still change before a first release.

For a conversation, `lemma --report FILE` and `lemma resume ID --report FILE` write one such object on a line of its own
whenever it has worked on a question. After `/resume` there is another line for the same question, which counts only what
has been asked since. Opening a conversation, looking at it or ending a question that waits adds nothing. Without the option, Lemma keeps none of
this.

It contains numbers, codes and the names of models. It contains no prompt, answer, note, key, account or email address.
The name of a model that you have tuned yourself can contain the name of your organization. Lemma sends the report to
nobody.

`null` means that nobody knows, or that there is no such thing: no limit, no code, no provider. It never stands for
zero.

| Field | Meaning |
| --- | --- |
| `version`, `lemma` | Of the report, and of the program |
| `began` | Milliseconds since 1970 |
| `conversation`, `goes_on` | The ID of the saved conversation, and whether this goes on with a question from before. `null` and `false` for `lemma run` |
| `auth`, `provider` | `chatgpt` or `api_key`, and whose models answered |
| `asked` | The `model` and the `effort` of the requests. Without an effort the model decides |
| `served` | The `models` and `efforts` that the provider says it has used for the model that answers. Not every provider says that |
| `persist`, `limits` | How long the run could have gone on, as it was set at the beginning: `requests`, `seconds` and `dollars` |
| `native` | `true` if OpenAI itself was to keep the model at the question, see [Native Persist](../README.md#native-persist). `asked.effort` is `null` then, because OpenAI manages it. Otherwise this field is missing |
| `reason` | How it ended, as in [the table of outcomes](../README.md#scripts) |
| `code` | Why it ended like that, if there is more to say. Some are in [the protocol](protocol.md#codes), and others name a limit, such as `requests`, or come from the provider, such as `rate_limit_exceeded` |
| `detail` | What helps to find out more: the HTTP status, the provider's name for the request, how the provider has reported a failure, and when the reply broke off |
| `provisional` | If there is work but no answer: the number of the `attempt` that it comes from, and whether the model had finished it, as `complete`. The work itself is not in here, but `--attempt` keeps it. `null` with an answer or without any work |
| `answer` | `whole` if the last reply was complete and an answer. `part` if it broke off, only said what comes next, or came from a model that declined. `none` without any words. A whole answer can still settle only a part of the question, or be wrong |
| `waits` | Whether `/resume` can still go on with the question. `null` for `lemma run` |
| `is_delivered` | Standard output has taken all of it, or there was nothing to take. `null` for a conversation |
| `is_supported` | The answer cites evidence that a check has accepted. That is about what the check has looked at, and not about the rest of the answer |
| `ms` | Milliseconds until the `first_text` came from the provider, and in `total`. With `--persist`, `--native-persist` or `--delegation` standard output gets nothing before the end |
| `web` | Only if the model could search the web or has done so: what was `asked` for, `live` or `cached`, and what it has `looked` at, as numbers and without a word of it: `searches`, their `queries`, `pages`, `finds` within a page, what of these `failed`, and `others` |
| `requests`, `attempts` | How many there were, with those that were turned away or never left. After `/resume` this counts the whole question, and so do `idle` and `dollars` |
| `earlier_requests` | How many of them are from before this line. Everything else counts only the others |
| `calls` | What the model has called: `notes`, `reports` on where it stands, `recalls` of earlier items, `checks`, `others`. Without the calls of replies that were not complete |
| `checks` | How many checks have `accepted` something. The others count as `rejected`, also if they could not run or had no result |
| `idle` | Replies that got no further: how many had nothing but `notes` or a report that nobody can read, how many came `in_a_row` in the end and at `most_in_a_row`, and how often the next request went without tools because of that, as `withheld` |
| `condensed` | How often the conversation became too long and went on with a record of itself |
| `tokens` | Sums over all requests, see below |
| `unknown` | For each of these sums, how many requests are missing in it. Unless that is 0, the sum is a lower bound |
| `longest_input` | The most tokens that one request has read. A lower bound as well unless `unknown.input` is 0 |
| `dollars` | What the run has cost at list prices, or may still have cost. This is not exact if `unknown.cached` or `unknown.cache_written` is not 0. A plan has no price for a request. After `/resume` this is `null` if Lemma does not know what the requests before have cost |
| `reasoning_replay` | What OpenAI says it has left out of the model's earlier reasoning, over all requests, see [below](#reasoning-that-goes-back). `null` without any such request |
| `helpers` | Only if somebody has [helped](../README.md#helpers): how many of the `requests` were theirs. These count in `web`, `tokens`, `unknown`, `longest_input` and `dollars` as well, but `calls`, `checks`, `idle`, `condensed`, `reasoning_replay` and `each` are only about the model that answers |
| `each` | The same for each request |

Every request contains the conversation so far, so `tokens.input` counts the same words again with each of them. Until
the conversation is condensed, that sum grows roughly with the square of the number of requests. How full the model was
is `longest_input`. Of the input, `cached` came from a cache of the provider and `new` did not. The part of `new` that
went into one is `cache_written`. `reasoning` is part of `output`. What was turned away, or is known never to have left,
counts as zero. Anthropic counts what comes from its cache separately, so if it does not say how much that was,
`unknown.cached` is not 0 and `input` is without it.

Lemma keeps no list of mathematical objections. What a model has against its own argument is in its answer.

An entry of `each` has the `number` of the request and of its `attempt`, its `calls`, `tokens` and `dollars`, the `model`
and `effort` that the provider names for a complete response, and:

| Field | Meaning |
| --- | --- |
| `fate` | `answered` if there is a complete response, `ended` if the provider has finished without one that Lemma can use, `rejected`, `unsent`, or `unknown` if the reply broke off or the server failed. Lemma does not send any of them again |
| `code` | Why there was no complete response. If the provider has given no code that Lemma knows, this is `unknown` in the middle of a reply, and `http_` with the status or `forbidden` instead of one |
| `ended_by` | The event with which the provider has ended the response, such as `response.completed` or `response.failed`. `null` if there was none, whatever the HTTP status says |
| `error` | How the provider has reported the failure, see below. `null` if it has reported none, for example because the connection broke off before all of it had come |
| `trace` | The HTTP status, what the provider calls the request, and how it has reported a failure, for its support |
| `http_status` | `null` if nothing has come |
| `request_id` | `known` if `trace` has that name, `withheld` if it does not look like one, `null` if there was none |
| `tools` | `auto` if the model could call the tools that the request has offered, `none` if this request forbade it, `null` if there were none |
| `web` | What the request has `allowed` of the web, and what the model has `looked` at then. `null` if it was off |
| `usage` | What the provider has said about `tokens`: `complete`, `partial` if some numbers are missing, `malformed` if something about it makes no sense, `missing` if there is nothing. `null` if the request was turned away or never left |
| `bytes` | The size of the request |
| `new_window` | Whether the conversation had become too long, so that this request began with a record of it |
| `reasoning_replay` | What the request contained of the model's earlier reasoning, see [below](#reasoning-that-goes-back). `null` for Anthropic, and for a request that never left |
| `events`, `has_ended` | How many events came, and whether the provider has said that the response is over |
| `ms.sent` | When the request was sent, counted from the beginning of the run. `null` if it never left. All that follow are counted from here, or from when Lemma tried |
| `ms.head` | When the response began |
| `ms.first_data`, `ms.first_event` | When something came first, and when the first event came that made sense |
| `ms.text` | When the first words came that a person can read |
| `ms.data`, `ms.event` | When something came last, and when the last event came that made sense |
| `ms.terminal` | When the event in `ended_by` came |
| `ms.silence` | The longest that Lemma has waited for anything to come |
| `ms.total` | When Lemma was done with it: after that event, or once the connection was over or given up |

What a server says about a failure can repeat a question or a key, so a report never contains it. `error.code` only says
what there was:

| `error.code` | Meaning |
| --- | --- |
| `known` | A code that Lemma knows. It is in `code`, or in `trace` if Lemma has checked the sign-in since |
| `unfamiliar` | Something that looks like a code, but Lemma does not know it |
| `withheld` | A text that does not look like a code |
| `null`, `missing` | The provider has said that there is no code, or has not mentioned any |
| `malformed` | Something else where the error or its code belongs |

`error.type` and `error.parameter` name the kind of error and the field of the request, if Lemma knows them. An error
of Anthropic has a type and no code, so there the type counts as the code.

OpenAI uses `invalid_prompt` both for a policy and for a mistake in the request, and only its message tells which. Lemma
compares that message with a few known words. It does the same if the code is missing, new, or as general as
`invalid_value`. `error.cause` is all that is left of it:

| `error.cause` | Meaning |
| --- | --- |
| `policy_suspected` | The message speaks of a policy or says that something was flagged. OpenAI does not document its words, so this is no proof |
| `input` | It does not, and the error names a field that is wrong |
| `unknown` | It can be either |
| `null` | The code says enough, or this is no such error |

Lemma does the same in all three cases: it does not go on with this question, in this form or in another. There are two
exceptions. If the status is 401, 408, 429 or 500 and above, the account, its limits or the server are in the way, and
`/resume` can go on later. If the field is `tool_choice` and the message does not speak of a policy, Lemma asks once
without that field. The question stays in the conversation, so a new one there sends it along.

## Reasoning that goes back

OpenAI returns what a model has thought as sealed items. Nobody but OpenAI can read them. Lemma sends them back
unchanged with the next request, so that the model can go on from there. OpenAI leaves some of them out if they do not
fit, and it answers all the same. It can say so in its response, and this is how a report counts that:

| `each[].reasoning_replay` | Meaning |
| --- | --- |
| `items_sent` | How many reasoning items the request contained |
| `encrypted_items_sent`, `encrypted_bytes_sent` | How many of them were sealed, and the length of the sealed text alone. This is a part of `bytes`. It is no number of tokens, and it does not say how much of the model's context it takes |
| `items_returned` | How many new ones a complete response has brought. `null` without one |
| `removal_report` | `available` if OpenAI has said what it has left out, which can be nothing. `unavailable` if it has said nothing about it. `malformed` if Lemma cannot read what it has said |
| `items_removed`, `removal_reasons` | How many it has left out, and why. `null` unless there is a report |
| `context` | How far back the model was to use its reasoning, as OpenAI says: `all_turns`, `current_turn`, or `other` for anything else |

The reasons are those of OpenAI. `prefix_mismatch`: something before the item is not what it was. `model_mismatch`: it
comes from a model that this one cannot follow. `organization_mismatch` and `end_user_mismatch`: it belongs to somebody
else. `turn_boundary`: it is from an earlier question. `other` counts every reason with another name.

Without a report, nobody knows whether anything was left out. And if nothing was, that does not say that the model has
made any use of it.

For the whole run there are `reports` with the number of requests of each kind, `requests_with_removals`,
`requests_with_prefix_mismatch`, and the sums `items_removed` and `removal_reasons`. Only requests whose report is
`available` count toward these.

A new window leaves earlier reasoning out on purpose, and then `new_window` is `true`. In a saved conversation, another
`/effort`, another model or a new version of Lemma can also change what comes first in a request. OpenAI may then report
a `prefix_mismatch`.

## Times

A model can think for a long time before it writes anything. As long as `ms.data` goes on, the connection works. If a
reply breaks off, these times show whether it was silent before. The code says how it ended: `connection_silent` after
ten minutes in which nothing came, or one or two in which nothing could be sent, `stream_ended` if the other side came
to a proper end too early, and `connection_lost` if the connection was cut. Nobody can tell from here who has cut it.
