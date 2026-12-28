# The line protocol

`lemma serve --stdio --profile NAME` lets a host program talk to Lemma. Both sides write one JSON object per line in
UTF-8. Standard output carries nothing else. This describes version 1. It may still change before a first release.

A host pays with the API key saved for its own profile. It never gets the key or the ChatGPT plan of the person who uses
`lemma` in a terminal, and it cannot see their conversations or those of another profile.

`--provider openai` or `--provider anthropic` says whose models answer. Without it, that is OpenAI. A profile has one
key for each. The choice holds for the whole process, and nothing a host sends can change it. If one of the two has no
key, Lemma never uses the other instead. A host that has said `--provider` finds its choice as `provider` in `ready`.

## Commands and replies

Every command has `v` (always 1), `op` and `id`, a name of 1 to 128 bytes that the host chooses. The reply repeats the
`id`. Commands with fields that do not belong to them are refused. A line can have up to 1 MiB.

```text
→ {"v":1,"op":"hello","id":"h1"}
← {"v":1,"event":"ready","id":"h1","demo":false,"durable":false,"auth_methods":["api_key"],"capabilities":["start","stop","shutdown","cost_limit"]}
→ {"v":1,"op":"start","id":"s1","prompt":"hello"}
← {"v":1,"event":"accepted","id":"s1","run":"r1","seq":1,"auth":"api_key"}
← {"v":1,"event":"text","run":"r1","seq":2,"delta":"Hello!"}
← {"v":1,"event":"finished","run":"r1","seq":3,"reason":"answered"}
```

This is the simple form. Nothing is saved, and everything ends with the session. A host that wants saved conversations
says so in `hello`:

```text
→ {"v":1,"op":"hello","id":"h1","capabilities":["durable","attach","history","usage"]}
← {"v":1,"event":"ready","id":"h1","demo":false,"durable":true,"auth_methods":["api_key"],"capabilities":["start","stop","shutdown","durable","attach","history","usage","control","cost_limit"]}
```

Such a host can add `recovery`. Then a run that a failure or a limit would have ended waits instead, see
[below](#going-on-after-a-failure). `ready` repeats it among the capabilities. Without it everything stays as it was.

If conversations cannot be saved, `ready` says `"durable":false` and gives the reason in `code`. Lemma then refuses
everything but `shutdown` with the same code. It never goes on without saving when a host has asked for that.

The rest of this page is about saved conversations.

| Command | Fields | Reply |
| --- | --- | --- |
| `start` | `prompt`, `conversation`?, `persist`?, `limits`?, `auth`? | `accepted` with `run`, `conversation` |
| `queue` | `conversation`, `prompt`, `persist`?, `limits`? | `ack`: `queued` or `held` |
| `list` | `before`? (a conversation), `limit`? (1–200, usually 50) | `list`, the latest first |
| `history` | `conversation`, `before`? (`{run, seq}`), `limit`? (1–500, usually 100) | `history`, one page |
| `attach` | `run`, `after_seq`? (usually 0) | `attached`, then the events after that one |
| `status` | `run` | `run` |
| `usage` | `conversation` or `run` | `usage` |
| `stop` | `run` | `ack`: `stopping` or `finished` |
| `pause` | `run` | `ack`: `pausing` |
| `resume` | `run`, with `recovery` also `limits`? | `ack`: `active` |
| `provisional` | `run`, only with `recovery` | `provisional` |
| `steer` | `run`, `prompt` | `ack`: `amended` |
| `set_persist` | `run`, `on` | `ack` with the state of the run |
| `presence` | `present` | `ack`: `present` or `absent` |
| `allow_background` | `run`, `seconds` (1–86400) | `ack`: `allowed` |
| `revoke_background` | `run` | `ack`: `revoked` |
| `shutdown` | | `ack`: `closing` |

A field that is `null` counts as left out.

A command for a run that is over changes nothing. Its `ack` says `finished` and why.

`limits` is `{"requests": N, "seconds": N, "dollars": "0.50"}`, all of them optional. Without them a run gets 24
requests, and with `persist` also 15 minutes. All times are milliseconds since 1970.

`dollars` is text with up to four decimal places. Before each request Lemma adds up what the run has cost, what requests
without a known cost could have cost, and the most that this one could. If that is more than the limit, the request does
not leave, and the run ends with `limit` and the code `cost`. Nobody gets a limit in dollars from Lemma without asking
for it. If Lemma does not know the prices of the model, or knows only old ones, it refuses such a run at once. It uses
list prices without taxes or discounts. A request to Anthropic can cost 10% more if the workspace keeps its data in the
United States. Lemma sets that aside for each request and counts it only if the provider says so.

## Runs

A process works on one run at a time. A conversation has at most one run that is not over, apart from questions that
wait for their turn, and only one process works on it.

| State | Meaning |
| --- | --- |
| `queued` | Follows by itself once the run before it is answered |
| `held` | Saved and not sent. Only `resume` sends it, and what is queued later waits behind it |
| `active` | A process works on it |
| `paused` | Can go on, but only after `resume`. `code` says why |
| `finished` | Over. `reason` says how |

Reasons are `answered`, `supported` (a check has accepted the evidence), `unverified`, `partial` (a part is settled, by
the model's own account), `blocked`, `stopped`, `limit`, `refused`, `incomplete`, `interrupted`, `failed` and `paused`.
The last one means that a limit or a server has ended a request that may have cost something. `code` says what, and
there is nothing to resume unless the host has asked for `recovery`. `unverified` with the code `candidate` is a whole
answer, such as a proof, that only the model vouches for. `blocked` with the code `reported` means that the model says
so. With `no_progress`, reply after reply only kept notes or called tools without getting any further. Without a code,
another attempt has added nothing new. None of these says that an answer is right, except for what the check behind
`supported` has tested.

- **Stop** takes effect at once, even if its `ack` comes later. It is final. Questions that were to follow are held.
  After an `error`, the run still does not go on unless a `resume` asks for it, but only an `ack` says that it is over.
- **Pause** lets the current step finish. Until then `resume` is refused with `busy`. A deadline goes on while a run is
  paused. If that step was the last one, the run ends as usual, and what is queued behind it is held.
- **Steer** adds to the question. The next request contains it, and the run is not answered before that. If the run ends
  without another request, for example after `stop`, the addition stays open in the conversation, and the next question
  contains it. An action that the model has asked for before does not begin once it is there.
- **Persist** can be turned on or off during a run. Turning it on again never extends the deadline.
- **Nobody there.** A host that says `"present":false` keeps the current step, but no further request leaves until
  somebody is back or `allow_background` permits it for this run. The permission ends after its time, with
  `revoke_background` and with `steer`. The run then pauses with `consent_required`. A new process assumes that somebody
  is there.

## Events

```text
{"v":1,"event":"accepted","prompt":"…","run":"r…","seq":1}
{"v":1,"event":"text","delta":"…","run":"r…","seq":2}
{"v":1,"event":"check","call":"…","name":"…","accepted":true,"summary":"…","evidence":"…","run":"r…","seq":3}
{"v":1,"event":"attempt","attempt":2,"run":"r…","seq":4}
{"v":1,"event":"amended","text":"…","run":"r…","seq":5}
{"v":1,"event":"addressed","item":42,"how":"…","run":"r…","seq":6}
{"v":1,"event":"condensed","item":60,"run":"r…","seq":7}
{"v":1,"event":"withheld","run":"r…","seq":8}
{"v":1,"event":"paused","code":"held","requests":2,"checks":1,"attempts":1,"run":"r…","seq":9}
{"v":1,"event":"resumed","run":"r…","seq":10}
{"v":1,"event":"finished","reason":"answered","requests":3,"checks":1,"attempts":1,"run":"r…","seq":11}
```

- `addressed` is what the model says about how it dealt with something from `steer`. Nobody has checked that.
- `condensed` means that the conversation has become too long for the model. From here on it reads a record of
  everything up to that item, and can look up the rest. This costs no request, and `history` stays complete.
- `withheld` means that three replies in a row got no further, so the next request allows no tool. It counts like any
  other. If the provider turns down such a request, another one follows that allows them, and only asks for words.
- `amended` also comes at the end of a run for something from `steer` that no request contained.
- `paused` and `finished` have `unaddressed` if this run got something from `steer` that nobody has dealt with, and say
  how much. Without `persist` an ordinary answer covers what was added. What earlier runs left open is not counted.
- After a process has ended unexpectedly, `attempt`, `amended`, `condensed` and `withheld` can come once more for the
  same thing.
- With `recovery`, `paused` and `finished` have `provisional` if there is work but no answer, and `paused` has the
  `reason` that would have ended the run. `resumed` has the new `limits` if `resume` has added to them.
- With a limit in dollars, `paused` and `finished` also have `dollars`: what the run has cost or may still have cost.
  It is missing if nobody can say that.
- There can be more kinds of events later. A host skips those that it does not know.

A change to a run is saved before its `ack`. After that, no request begins in spite of it.

The events of a run are numbered from 1 without gaps. Lemma sends an event only after saving it, so a host has never
seen anything that a later process does not know. The session that starts or resumes a run gets its events without
`attach`. The `accepted` reply to `start` stands for event 1.

`attach` sends everything after `after_seq` and then goes on live, also while another process works on the run. A cursor
beyond the last event is refused with `invalid_cursor`. After `paused`, more follows only once the run is resumed or
stopped. If the key of the profile changes, an `error` with the `id` of the `attach` ends the events.

Replies can overtake events, except for `attached`: every event of that run after it belongs to this `attach`.

An error is `{"v":1,"event":"error","id":…,"code":…,"retryable":…}`.

## Coming back

Send a command again with the same `id` if its reply was lost, also from a new process. A repeated `start` returns the
run that it led to, with its `state`, and sends nothing. A repeated `stop`, `pause`, `resume`, `steer`, `set_persist` or
`allow_background` returns the first reply. The same `id` with anything else in it is a `conflict`. The same prompt
under a new `id` is a new question.

If a process ends in the middle of a run, the next one that looks at it finds one of two states:

- `paused` with `interrupted`: nothing was on its way. `resume` goes on from there, and finished checks are not
  repeated.
- `finished` with `interrupted` and `request_unresolved`: a request may have reached the provider, and nobody knows what
  became of it. Lemma never sends it again. It counts as one unresolved request. The provider may have declined to work
  on this, so nothing goes on with the run, with or without `recovery`. `provisional` still has its work. After an
  orderly `shutdown` during a request, Lemma knows that it has cut the reply itself. Then the run is `paused` with the
  same reason and code if the host has `recovery`.

Looking at conversations, repeating a command and attaching never send a request.

A run that ends with `interrupted` and one of the codes `connection_silent`, `stream_ended` or `connection_lost` had a
request on its way. It may have cost something, and Lemma never sends it again.

## Going on after a failure

This is for hosts that have asked for `recovery`. Work that the model has finished is saved before the next request
leaves. What happens to that request does not change it.

```text
← {"v":1,"event":"paused","reason":"interrupted","code":"connection_lost","requests":3,"checks":0,"attempts":2,"provisional":{"attempt":2,"complete":true},"run":"r…","seq":12}
→ {"v":1,"op":"provisional","id":"p1","run":"r…"}
← {"v":1,"event":"provisional","id":"p1","run":"r…","conversation":"c…","attempt":2,"complete":true,"text":"…"}
→ {"v":1,"op":"resume","id":"g1","run":"r…","limits":{"requests":5,"seconds":600}}
← {"v":1,"event":"ack","id":"g1","run":"r…","state":"active"}
```

- **Work without an answer.** `provisional` is the last attempt that the model has finished. `"complete":false` means
  that it has finished none, and this is what it had written next to its calls. Neither is an answer, and nothing has
  checked it. The command reads the file and asks nobody. Without such work the code is `no_attempt`.
- **What waits.** A run waits after a lost connection, an error of the provider, a cut reply, or a limit, and if its
  process has ended between two requests. It is over after `stop`, after `refused`, after a policy of the provider, with
  `no_progress`, and if the provider has turned a request down as invalid or for a reason that Lemma does not know. If
  Lemma could not save how a request has ended, that is the end as well.
- **Going on.** Nothing goes on without `resume`, and that is always a new request with a number of its own. The lost
  one stays unresolved and keeps counting toward every limit. The new one contains everything that is saved, says that
  the last reply broke off, and repeats no check. If the provider can no longer read the conversation, the new request
  begins with a record of it, as after `condensed`.
- **More.** The `limits` of `resume` are added to what the run could use before. Whatever is left out stays as it is,
  and time counts from now if it was over. `resume` alone adds nothing, so after a limit the run stops there again. A
  run without such a limit answers with `no_such_limit`. While a run is not paused, the code is `not_paused`, and
  nothing is added. The same `id` never adds twice.
- **Something else.** A run that waits blocks a new `start` with `run_open`. `stop` ends it. Its work can still be read.
- **Who pays.** Only the key that the run began with can go on with it. Any other gets `payer_changed`.

If a host without `recovery` works on the same profile, its rules hold for the runs that it finds or resumes.

## Usage

```text
{"v":1,"event":"usage","id":"u1","conversation":"c…","auth":"api_key","runs":2,"requests":3,"attempts":2,"checks":0,
 "active_ms":5120,"tokens":{"input":900,"cached":300,"cache_written":0,"output":120,"reasoning":40},
 "unknown":{"requests":1,"cached":1,"cache_written":2,"reasoning":1},"unresolved":1}
```

This is one line in reality. `tokens` adds up what the provider has reported. `input` is everything the model has
read. `cached` is the part of it that came from a cache, `cache_written` the part that went into one, and `reasoning` is
part of `output`. `unknown.requests` counts the requests of which nobody knows any numbers. The other three count
those that reported their tokens without this part. A sum is a lower bound unless both numbers are 0.

If anything has a price, there is also `"dollars":{"spent":"0.0312","reserved":"0.00"}`. `spent` is what
the reported tokens cost at list prices, and `reserved` the most that requests under a limit in dollars may have cost if
nobody knows. Requests without such a limit reserve nothing. If nobody knows what some of them have cost, for example
because they were served at another tier, `unpriced` says how many, and the other two numbers are without them.

## Codes

| Code | Meaning |
| --- | --- |
| `busy`, `conversation_busy`, `history_busy` | Something else is going on: here, in another process, or in the file. Try again |
| `run_open` | An earlier question of this conversation is not over. Nobody knows how long that takes, so `retryable` is false |
| `not_active` | The run is over or has not begun |
| `not_paused` | Only a run that is paused can get more |
| `no_such_limit` | The run has no limit of this kind, so there is nothing to add to |
| `no_attempt` | There is no work without an answer |
| `conflict` | This `id` was used for something else |
| `invalid_cursor`, `invalid_request` | The command makes no sense |
| `unknown_run`, `unknown_conversation` | There is none with this name |
| `payer_changed` | It belongs to another key or provider. Put that key back, or begin a new conversation |
| `api_key_required`, `auth_not_allowed` | There is no key for this profile and provider, or the host may not use this way to pay |
| `history_newer`, `history_damaged`, `history_unavailable`, `history_full` | The file is from a newer version, damaged, out of reach, or the disk is full. Lemma leaves it as it is |
| `context_full` | What cannot be left out is too long for the model. The run is paused, and nothing is lost |
| `cost_unsupported`, `prices_outdated` | No limit in dollars is possible for this model or with this old version |
| `connection_silent` | Nothing at all came for ten minutes, or nothing could be sent for one or two, so Lemma gave up. A model that thinks does not count as silent as long as its provider sends something |
| `stream_ended` | The provider, or something on the way there, has properly ended a response that was not complete |
| `connection_lost` | The connection was cut. It can have been the provider, the network or this computer |
| `request_timeout` | The provider says that the request took too long |
| `unknown` | The provider has reported a failure without a code that Lemma knows. `detail` says in which form |
| `time` | The time limit of the run is over |
| `cost_unknown`, `cost_uncounted` | The run waits: this model, or an earlier request of the run, has no known price |

## Where it is

Conversations are in `host-NAME\conversations.db` below `%LOCALAPPDATA%\Lemma`, or below `LEMMA_HOME` if the host sets
that to the full path of another folder. The file and those that SQLite keeps next to it are not encrypted, and Lemma
does not check who may open the folder. It should belong to the user alone and be on a disk of this computer. A host
that deletes these files also deletes what Lemma knows about earlier commands and requests without a known end. If it
then sends one of those commands again, that is a new request.

## What a host has to do

- Read all the time. Lemma holds back up to 256 KiB of events and then waits. A host that takes no reply for five
  seconds is taken for dead.
- Close standard input when it is done. Lemma then saves the run as described above and exits.
- Accept lines somewhat longer than 1 MiB, because `accepted` repeats the prompt.
