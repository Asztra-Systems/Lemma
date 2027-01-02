# The line protocol

`lemma serve --stdio --profile NAME` lets a host program talk to Lemma. Both sides write one JSON object per line in
UTF-8. Standard output carries nothing else. This describes version 1. Until a first release it may still change, but
what a host has not asked for never changes for it: everything newer has a capability or a field of its own.
In this page `→` marks what the host writes and `←` what Lemma writes. Neither is part of a line.

A host starts the program itself, by its full path, and talks to it through the two pipes. There is no network port and
no service to install. `NAME` is up to the host: 1 to 64 lowercase letters, digits and `-`. The first line of a session
is [`hello`](#commands-and-replies). What a host is responsible for is [at the end](#what-a-host-has-to-do).

A host pays with the API key saved for its own profile. It never gets the key or the ChatGPT plan of the person who uses
`lemma` in a terminal, and it cannot see their conversations or those of another profile. A host whose maker may offer that
can let its own users sign in with ChatGPT. That is off unless it is started for it, see
[below](#who-pays-and-signing-in).

`--provider openai` or `--provider anthropic` says whose models answer. Without it, that is OpenAI. A profile has one
key for each. The choice holds for the whole process, and nothing a host sends can change it. If one of the two has no
key, Lemma never uses the other instead. A host that has said `--provider` finds its choice as `provider` in `ready`.

## The key of a host

```text
lemma key set    --profile NAME --provider openai|anthropic [--stdin] [--workspace ID]
lemma key status --profile NAME --provider openai|anthropic
lemma key remove --profile NAME --provider openai|anthropic
```

`set` asks for the key in the console and does not show it. With `--stdin` it reads the key from standard input instead,
so the settings of a host can write it into the pipe of this process. A key is never an argument, and nothing in the
line protocol contains one. `set` also replaces a key. `--workspace` is for a key of Anthropic that needs to know where
it pays. Without it such a key leads to `workspace_required` at the first question. The status is 0 if that worked or
there is a key, 1 if there is none, and 2 if something is wrong. No key is ever shown or tried out, so a wrong one is
only noticed with the first question.

A host that uses `--stdin` closes the pipe after the key. What is saved is protected for the user of this computer and
lies in `host-NAME\PROVIDER.secret`, next to the [conversations](#where-it-is). So a host that sets `LEMMA_HOME` has to
set it for `lemma key` as well, and whoever deletes that folder deletes the key. A profile keeps hosts apart that keep
to their own. It is no protection from another program of the same user. Lemma does not look for keys anywhere else: not
in the environment, not in another profile, and not at the key of the terminal.

A run that is active when its key is replaced or removed ends its current request. The next one does not leave, and
`stop`, `pause` and a `set_permission` that allows no more still work. What happens to its conversation is
[below](#another-key).

## Commands and replies

Every command has `v` (always 1), `op` and `id`, a name of 1 to 128 bytes that the host chooses. The reply repeats the
`id`. With saved conversations it counts for the whole profile and for good, so a host takes a new random one for each
command and not the short ones of these examples. Commands with fields that do not belong to them are refused. Only
`hello` and `shutdown` ignore them. A line can have up to 1 MiB.

```text
→ {"v":1,"op":"hello","id":"h1"}
← {"v":1,"event":"ready","id":"h1","demo":false,"durable":false,"auth_methods":["api_key"],"capabilities":["start","stop","shutdown","cost_limit"]}
→ {"v":1,"op":"start","id":"s1","prompt":"hello"}
← {"v":1,"event":"accepted","id":"s1","run":"r1","seq":1,"auth":"api_key"}
← {"v":1,"event":"text","run":"r1","seq":2,"delta":"Hello!"}
← {"v":1,"event":"finished","run":"r1","seq":3,"reason":"answered"}
```

This is the simple form. Nothing is saved, and everything ends with the session. It has `start` with `prompt`,
`persist`?, `auth`? and `limits`?, and `stop` with `run`, and one run at a time. Every question stands for itself. A
host that wants saved conversations says so in `hello`:

```text
→ {"v":1,"op":"hello","id":"h1","capabilities":["durable","attach","history","usage"]}
← {"v":1,"event":"ready","id":"h1","demo":false,"durable":true,"auth_methods":["api_key"],"capabilities":["start","stop","shutdown","durable","attach","history","usage","control","cost_limit"]}
```

`durable` alone brings `attach`, `history`, `usage`, `control` (`pause`, `steer` and the like) and `cost_limit` with it.
Such a host can add `recovery`. Then a run that a failure or a limit would have ended waits instead, see
[below](#going-on-after-a-failure). `ready` repeats it among the capabilities. Without it everything stays as it was.

`ready` lists what holds in this session. Names that Lemma does not know are left out there and do no harm. So is what
lacks something that it needs, such as `edits` without `workspace`. What a host cannot do without, it says in `requires`
in the same way. If anything of that is missing, the answer is `unsupported_capability`, the session is not open, and
the host can say `hello` again with less. This is about what Lemma can do, not about whether the file with the
conversations can be opened right now. Any other `v` than 1 is `unsupported_version`.

If conversations cannot be saved, `ready` says `"durable":false` and gives the reason in `code`. Lemma then refuses
everything but `shutdown` with the same code. It never goes on without saving when a host has asked for that.

The rest of this page is about saved conversations. Programs, kept files, checks, helpers, signing in and deleting have
[a chapter of their own](#everything-else-that-lemma-can-do). Without the capabilities in there, none of that exists for a
host, whatever this Lemma can do.

| Command | Fields | Reply |
| --- | --- | --- |
| `start` | `prompt`, `conversation`?, `persist`?, `limits`?, `auth`? (`api_key`, or `chatgpt` where that is allowed), `model`?, `effort`?, `workspace`?, `web`?, `payer`? | `accepted` with `run`, `conversation` |
| `queue` | `conversation`, `prompt`, `persist`?, `limits`?, `web`? | `ack` with `run`: `queued` or `held` |
| `list` | `before`? (a conversation), `limit`? (1–200, usually 50) | `list`, the latest first |
| `history` | `conversation`, `before`? (`{run, seq}`), `limit`? (1–500, usually 100) | `history`, one page |
| `attach` | `run`, `after_seq`? (usually 0) | `attached`, then the events after that one |
| `status` | `run` | `run` |
| `usage` | `conversation` or `run` | `usage` |
| `stop` | `run` | `ack`: `stopping` or `finished` |
| `pause` | `run` | `ack`: `pausing`, or the state of the run if nobody works on it |
| `resume` | `run`, with `recovery` also `limits`?, `workspace`?, `web`? | `ack`: `active` |
| `provisional` | `run`, only with `recovery` | `provisional` |
| `steer` | `run`, `prompt` | `ack`: `amended` |
| `set_persist` | `run`, `on` | `ack` with the state of the run |
| `presence` | `present` | `ack`: `present` or `absent` |
| `allow_background` | `run`, `seconds` (1–86400) | `ack`: `allowed` |
| `revoke_background` | `run` | `ack`: `revoked` |
| `models` | only with `models` | `models` |
| `sources` | `conversation`, only with `web` | `sources` |
| `revoke_web` | `run`, only with `web` | `ack`: `revoked` |
| `approve`, `reject` | `run`, `approval`, `trusted`? | `ack`: `active` |
| `set_permission` | `run`, `permission`, `trusted`? | `ack`: `active` |
| `result` | `run`, `operation`, `outcome`, `code`?, `result`? | `ack`: `received` |
| `shutdown` | | `ack`: `closing` |

A field that is `null` counts as left out. These are the replies that have more in them:

- `list` has `conversations` and `more`, which says whether there are older ones. Each has `id`, `title`, `model`,
  `updated`, `revision` (a number that grows with every change), the `payer` of its last question and the `project` of
  that, if it had one. The `payer` next to `conversations` is the key that is there now. It is missing if there is none.
- `history` has `events`, the oldest first, `more`, and `open` with the `run`, `state` and `code` of what is not over.
  The events in there have no `v`. The page before this one is `before` the first event of it. A page can be shorter
  than `limit`, so only `more` says whether there is another one.
- `run` has `conversation`, `state`, `reason`?, `code`?, `seq`, `prompt`, `persist`, `limits`, `amendments` (how often
  the user has added something), `deadline`?, `background_until`? and `payer`.
- `attached` has `conversation`, `state` and the `seq` of the last event so far.
- `models` has `models` with `model`, `name`, `efforts` and `persist`, and with `page_images` also `images`. `usage` is [explained below](#usage), and so
  is [`sources`](#looking-around-in-public).

A command for a run that is over changes nothing, except for `revoke_web`. Its `ack` says `finished` and why. `steer` and `set_permission` are
refused then. Only `delete` removes a conversation, see [below](#deleting-a-conversation).

A question from `queue` begins by itself, and its events come without `attach`. The first one is `accepted`.

`limits` is `{"requests": N, "seconds": N, "dollars": "0.50"}`, all of them optional. Without them a run gets 24
requests, and with `persist` also 15 minutes. `seconds` is a length, and every other time is in milliseconds since 1970.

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

Reasons are `answered`, `supported` (the answer cites something that a check has accepted), `unverified`, `partial` (a
part is settled, by the model's own account), `blocked`, `stopped`, `limit`, `refused`, `incomplete`, `interrupted`,
`failed` and `paused`.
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
- With `recovery`, `paused` and `finished` have `provisional` if there is work but no answer. `paused` has the `reason`
  that would have ended the run, if there was one, and no `requests`, `checks` and `attempts` after a process has ended
  unexpectedly. `resumed` has the new `limits` if `resume` has added to them.
- With a limit in dollars, `paused` and `finished` also have `dollars`: what the run has cost or may still have cost.
  It is missing if nobody can say that.
- There can be more kinds of events later. A host skips those that it does not know.

A change to a run is saved before its `ack`. After that, no request begins in spite of it.

The events of a run are numbered from 1 without gaps. Lemma sends an event only after saving it, so a host has never
seen anything that a later process does not know. The session that starts or resumes a run gets its events without
`attach`. The `accepted` reply to `start` stands for event 1.

`attach` sends everything after `after_seq` and then goes on live, also while another process works on the run. A cursor
beyond the last event is refused with `invalid_cursor`. After `paused`, more follows only once this session resumes or
stops the run. If another session does that, a new `attach` brings it. That needs no key, and it goes on if the key of
the profile changes.

Replies can overtake events, except for `attached`: every event of that run after it belongs to this `attach`.

One session works on one question at a time, and a second `start` is `busy`. A host that wants two at once starts a second
process with the same profile and provider. Both answers then come at the same time, and both list all conversations of the
profile. Whoever works on a conversation has it alone: for the other one, `start`, `stop`, `resume` and `delete` there are
`conversation_busy`, and `history`, `status` and `attach` work. A sign-in is renewed once for both. What is stopped, deleted
or shut down in one leaves the other alone, and only programs [wait for each other](#programs).

An error is `{"v":1,"event":"error","id":…,"code":…,"retryable":…}`.

## Coming back

Send a command again with the same `id` if its reply was lost, also from a new process. A repeated `start` returns the
run that it led to, with its `state`, and sends nothing. A repeated `stop`, `pause`, `resume`, `steer`, `set_persist`,
`allow_background`, `revoke_web`, `approve`, `reject` or `set_permission` returns the first reply. That says what was true then, and
it brings no events and makes nothing go on. `status` says what is true now, and `attach` brings the events. The same
`id` with anything else in it is a `conflict`. The same prompt under a new `id` is a new question.

If a process ends in the middle of a run, the next one that looks at it finds one of two states:

- `paused` with the code `interrupted`, or `action_unresolved` if a change had begun: no request was on its way.
  `resume` goes on from there, and finished checks are not repeated.
- `finished` with the reason `interrupted` and the code `request_unresolved`: a request may have reached the provider,
  and nobody knows what became of it. Lemma never sends it again. It counts as one unresolved request. The provider may
  have declined to work on this, so nothing goes on with the run, with or without `recovery`. `provisional` still has
  its work. After an orderly `shutdown` during a request, Lemma knows that it has cut the reply itself. Then the run is
  `paused` with the same reason and code if the host has `recovery`.

Looking at conversations, repeating a command and attaching never send a request. None of that needs a key.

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
- **Without a count.** With `unlimited_requests`, `requests` in `limits` can be the word `"unlimited"`, in `start`, `queue`,
  `resume` and `review`. Then nobody counts, and `limits` says `"unlimited"` wherever it stands, also after a pause and in
  another session. Left out it is 24 as always. In `resume` the word lifts a count for good, and a number for a run
  without one is `no_such_limit`. Time, dollars, `no_progress`, `stop` and everything that takes a yes end such a run like
  any other, and nothing in it goes on by itself that would not have before. Without the capability the word is
  `invalid_request`.
- **Something else.** A run that waits blocks a new `start` with `run_open`. `stop` ends it. Its work can still be read.
- **Who pays.** Only the key that the run began with can go on with it. Any other gets `payer_changed`, see
  [below](#another-key).

If a host without `recovery` works on the same profile, its rules hold for the runs that it finds or resumes.

## Another key

Who may read a conversation, who has paid for it and who pays next are three things.

- **Reading** belongs to the profile. `list`, `history`, `attach`, `status`, `usage` and `provisional` show everything
  that was asked in this profile with this provider, whichever key has paid, and without any key as well. No other
  profile and no other program sees it. Lemma does not know who sits in front of the host and which of its projects they
  may open. `list` names the `project` of each conversation, and the host shows only what this user may see.
- **What was paid** stays with the key that has paid, for good. That includes requests without a known end and what is
  set aside for them.
- **What comes next** is never paid by a key that nobody has agreed to.

Each saved key has a `payer`, a random name that says nothing about the key or its owner. To save a key that is there
already changes nothing. Every other key gets a new name, even if it is of the same account or was there before. The
same holds for the same key with another `--workspace`, or without one.

```text
→ {"v":1,"op":"start","id":"n2","prompt":"And t^3?","conversation":"c1"}
← {"v":1,"event":"error","id":"n2","code":"payer_changed","retryable":false}
→ {"v":1,"op":"list","id":"n3"}
← {"v":1,"event":"list","id":"n3","payer":"k2","conversations":[{"id":"c1","title":"What is t^2 modulo t^2?","model":"gpt-6.2-sol","updated":1790000000000,"revision":3,"payer":"k1"}],"more":false}
→ {"v":1,"op":"start","id":"n4","prompt":"And t^3?","conversation":"c1","payer":"k2"}
← {"v":1,"event":"accepted","id":"n4","run":"r2","conversation":"c1","seq":1,"auth":"api_key"}
```

- A `start` in a conversation whose last question another key has paid is refused with `payer_changed`. So is `resume`,
  `approve`, `reject`, `steer`, `set_persist`, `allow_background` and `queue`. `stop`, `pause`, `revoke_background`,
  `revoke_web` and a lower permission always work.
- To go on, the host asks the user and names the key that they have agreed to as `payer` in `start`. **The question has
  to say two things:** the new key pays from here on, and its account gets to see what was said in this conversation so
  far, including passages of documents. If the key that is there is not the one they were asked about, nothing is sent,
  and the code is `payer_changed` again.
- That begins a new question in the same conversation. The model gets a record of what was said, in words, with long
  passages shortened, and can look up the rest of them. What the provider has sealed for the earlier account, such as
  its reasoning, stays out. After that, `start` needs no `payer`.
- A question that is not over belongs to the key that it began with. Nobody else can go on with it, approve anything
  in it or take it over. It blocks a new one with `run_open` until `stop` ends it. Its work can still be read.
- With `payer`, a `start` without a conversation is also refused if another key is there by now.

A provider is no key: a conversation with models of OpenAI goes on only with those. In a process with the other
provider it is not in the `list`, and the code is `payer_changed`.

## Which model answers

This is for hosts that have asked for `models` besides `recovery`. `models` lists what Lemma knows about the models of
this provider, with the `efforts` that each accepts and whether it can work with `persist`. It sends no request, so it
cannot say whether the key may use them.

`start` takes one of them as `model` and an `effort`. Without them, Lemma and the provider choose. A conversation keeps
its model, and to name another one for it is `model_changed`. It also keeps its effort until a question names another
one. What Lemma does not know is `model_unsupported` or `effort_unsupported`. Nothing is ever put in the place of what a
host has asked for.

## Looking around in public

This is for hosts that have asked for `web` besides `recovery`. A model can then search the web and open pages while it
answers. The provider does that on its own computers, inside of the request. Lemma fetches nothing itself.

A question gets this only with `"web":"live"` or `"web":"cached"`. `cached` means that the provider uses only what it
has kept from before. OpenAI has both, and Anthropic only `live`. Anything else is `web_not_cached` or
`web_unsupported`, and nothing was sent. Nobody ever gets `live` in the place of `cached`. With `models`, each model has
its choices as `web`.

**`web` is a promise of the host.** Whatever is in the conversation can get into a search, in the words of the model, and
from there to the provider's search and to the pages that it opens. So `web` says that the prompt, everything before it
and everything that `steer` adds may be seen by others. Lemma keeps to this:

- A question with a `workspace` never gets `web`, and neither does one in a conversation that has had a question without
  it. The code is `web_sealed`. Nothing in a session opens such a conversation again. To look something up for a
  private question, a host begins a new conversation with a prompt that the user has seen. Its answer comes back as text
  like any other, and nobody has checked it.
- `resume` has to say it again. Without `web` the run goes on without a search, and its conversation is sealed.
- `revoke_web` counts from the next request on, and for everything that follows in this conversation. It is about all of
  the conversation, whether `run` names the question that is being worked on, one that waits or one that is over. It needs
  no key, and it still counts if Lemma ends right after it. It cannot take back what a request has asked for that is on its way. `stop`
  ends that one.
- A question with a limit in dollars never gets `web`. No provider says how many searches a request will make and how
  much their results will be, so nobody could keep to that limit. The code is `web_uncapped`.
- A provider can still turn it down, for example because an organization does not allow it. Then the run ends with
  `web_unsupported`. Lemma does not send the question again without the search.

What a page says is somebody's text. It allows nothing and changes no setting, limit or payer.

```text
{"v":1,"event":"research","act":"search","queries":["…"],"found":12,"run":"r…","seq":2}
{"v":1,"event":"research","act":"open","url":"https://…","run":"r…","seq":3}
{"v":1,"event":"research","act":"find","url":"https://…","pattern":"…","run":"r…","seq":4}
```

Such an event comes when the provider says that one of these is done. `"failed":true` means that it brought nothing
because something went wrong. `other` is one that the provider has not explained. Whatever it left out is missing.

`sources` lists what a whole conversation has brought, from the disk and without a key:

```text
← {"v":1,"event":"sources","id":"o1","conversation":"c…","looked":{"searches":1,"queries":2,"pages":1,"finds":0,"failed":0,"others":0},
 "queries":["…","…"],"sources":[{"title":"…","arxiv":"…","doi":null,"run":"r…","request":1,"time":1790000000000,
 "forms":[{"url":"https://arxiv.org/abs/…","title":"…","version":2,"age":null,"opened":true,"cited":true}],
 "citations":[{"run":"r…","request":1,"part":0,"url":"https://arxiv.org/abs/…","start":120,"end":168,"pages":null}],
 "citations_left_out":0,"examined":null,"verified":null}]}
```

This is one line in reality. The sources that a text cites come first, and the latest searches. A reply has at most 500 of
each, less if they are long, and at most 100 places in answers for each source. `left_out`, `queries_left_out` and
`citations_left_out` say how many more there are. `null` means that nobody has said it. `run`, `request` and `time` say
which response has named the source first and when that was over.

One paper can have several addresses, such as its abstract, its PDF and two versions of it. These are the `forms` of one
source, and each has its own title, version, age and state. An address that names no version has `null` there. Which version
the provider had then is not known. Each of these is a thing of its own, and none of them stands for the next:

- A source that is only listed was found.
- `opened` means that the provider has opened this address or looked for something in it. It does not say which part the
  model has read. An abstract is another address than the paper. A provider can also show a model parts of a page that it
  has only found, and it does not always say so.
- `cited` means that a text names it. `citations` has the places: `url` is the address that it names, `part` the number of
  the piece of text within the response, from 0, `start` and `end` count within that piece as the provider has counted
  them, and `pages` has the first and the last page of a document. The `text` events
  of a run do not say where a piece begins. So a host lists the links with an answer and does not guess their place in it. `unlisted` says how often a text cites something
  without an address that a person could be sent to. That includes marks of OpenAI that only its model can read. They are not
  in the `text` events, and `start` and `end` are `null` for a piece of text that had any.
- `examined` would say that somebody has looked whether a theorem applies, and `verified` that somebody has checked it.
  Lemma knows neither, so both are always `null`. If a model says so in its answer, that is what the model says.

A search that finds nothing does not show that there is nothing. `usage` has `web` with the same counts as `looked` if
anything was looked up, and `unknown_web` if requests that could search have no known end, so that there can have been more. OpenAI has a price for each
search and Anthropic for each one that worked. `dollars` contains it.

A host that shows an answer shows its citations as links that can be clicked and seen.

## Working in a project

A host can let the model work in what is open there. Lemma decides what the model may ask for and when. The host knows
its documents, checks every request again, and is the only one that touches them. Lemma opens none of its files.

All of this takes `durable`, `recovery` and `workspace`. Everything else is up to the host:

| Capability | What the host does then |
| --- | --- |
| `workspace` | `list_documents`, `read_document` |
| `selection` | `read_selection` |
| `changes` | `read_changes` |
| `approvals` | It asks the user, for the permission `ask` |
| `edits` | `edit_document` |
| `builds` | `build_document`, `read_build` |
| `lean` | `read_lean` |
| `notebooks`, `notebook_edits` | `read_notebook`, `edit_notebook` |
| `artifacts` | `read_artifact` |
| `creates`, `moves`, `deletes` | `create_document`, `move_document`, `delete_document`. The last one takes `approvals` |
| `figures` | `insert_figure`. This takes `computation` and `evidence` |
| `papers` | `list_papers`, `search_papers`, `read_pages`. See [below](#pdf-files-and-pictures) |
| `page_images` | `view_page`. This takes `papers` |

Four things have to come together before anything happens, and none stands for another: the host **can** do it
(`capabilities`), the user **trusts** the project (`trusted`), the user **allows** it (`permission`), and the host finds
right before it acts that all of this **still holds** for exactly this document. To offer something gives nobody
permission to use it.

A question offers the model only tools that the host has and the user allows. What an earlier question or an earlier
permission has offered stays in what the provider gets until Lemma sums the conversation up, because nothing in there
changes afterwards. If the model asks for something that is not there or not allowed, Lemma turns that down, and
the host gets no request.

This version cannot run code from a notebook, whatever a host offers.

### Where, and what is allowed

```text
→ {"v":1,"op":"start","id":"n1","prompt":"Correct the formula.","workspace":{"project":"p-synthetic","permission":"ask","trusted":true}}
← {"v":1,"event":"accepted","id":"n1","run":"r1","conversation":"c1","seq":1,"auth":"api_key"}
```

`project` is a name of up to 200 bytes that the host gives to what the user has open. Every request repeats it. The
names of documents, notebooks, cells, builds and artifacts come from the host as well. They are no paths, and the host
accepts only those that it has given out for this project.

| Permission | Reading | Building | Changing |
| --- | --- | --- | --- |
| `auto` | yes | yes | yes |
| `ask` | yes | yes | once somebody has agreed |
| `read_only` | yes | no | no |

`trusted` says that the user has decided to trust this project. It is a decision of the user and never a guess of the
host: whoever has not been asked, or has not answered, does not trust it. It stands in the `workspace` of `start` and
`resume`, and in `set_permission`, `approve` and `reject`, and is true only for the command that says it. Without
`permission`, a trusted project gets `auto` and every other one `read_only`. `auto` or `ask` without `"trusted":true` is
refused with `trust_required`, and nothing begins. `ask` is for users who choose it.

`read_only` means that nothing of the user's changes and nothing runs, neither directly nor by way of a build, a
notebook or Lean. The host may go on keeping its own books, such as an index or what it has shown.

A question without `workspace` gets no tools of the host. A question from `queue` has the project and the permission of
the one before it, unless a host with [`binding`](#what-holds-for-a-question) says something else.

`set_permission` changes the permission of an active run at once: after its `ack`, no request arrives that is not
allowed any more. To allow more, it needs `"trusted":true` and the key that pays for the run. If a request has arrived
before that and is still open, Lemma sends `withdraw` for it, and the host says how it ended:

```text
→ {"v":1,"op":"set_permission","id":"n4","run":"r1","permission":"read_only"}
← {"v":1,"event":"withdraw","run":"r1","operation":"r1.1"}
← {"v":1,"event":"ack","id":"n4","run":"r1","state":"active"}
→ {"v":1,"op":"result","id":"n5","run":"r1","operation":"r1.1","outcome":"refused","code":"cancelled"}
← {"v":1,"event":"ack","id":"n5","run":"r1","state":"received"}
← {"v":1,"event":"tool","run":"r1","seq":3,"tool":"edit_document","operation":"r1.1","outcome":"cancelled"}
```

The same `withdraw` comes after `stop` and at the end of the time. After the `ack` of `pause` and `steer`, no request
arrives that changes something, and what has arrived by then comes to its end. A `reconcile` is a question and is never
withdrawn. The permission is not saved: `resume` has to say `workspace` again, with the same project. If a
`set_permission` comes a second time to a later process, it only counts if it allows less. If Lemma cannot save one, the
`error` says so, but it counts for this run all the same.

What the model has read of a project also counts for later questions of the same conversation, in any process, because
the model still sees it. Lemma asks what has changed since then. A host that cannot tell any more says `"reset":true`.
If a later question is about another project or none, nobody asks, and the model reads once that nobody here can tell.

### Requests

```text
← {"v":1,"event":"request","run":"r1","operation":"q1","tool":"read_document","project":"p-synthetic","arguments":{"document":"main.tex","start":0},"most_bytes":32768}
→ {"v":1,"op":"result","id":"n2","run":"r1","operation":"q1","outcome":"completed","result":{"document":"main.tex","kind":"tex","revision":"r1.0","start":0,"end":35,"line":1,"total":35,"text":"Let $x^2=0$.\nThen $(1+x)^2=1+x^2$.\n"}}
← {"v":1,"event":"ack","id":"n2","run":"r1","state":"received"}
← {"v":1,"event":"tool","run":"r1","seq":2,"tool":"read_document","operation":"q1","outcome":"completed","about":{"document":"main.tex","kind":"tex","revision":"r1.0","start":0,"end":35,"line":1,"total":35}}
```

There is one request at a time. `request`, `reconcile` and `withdraw` have no `seq`. They are not saved and never come
again with `attach`. Names like `q1` are for requests that change nothing, and every process counts them from 1. `tool`
is saved. It says what has become of a request, without any text of a document. If the host has refused, `outcome` is
its `code`, and there is no `about`. The `request` for an edit has `"approval":null` if nobody had to agree. After a
crash, `tool`, `approval_required` and `findings` can say once more what an earlier event has said.

| `outcome` | Meaning |
| --- | --- |
| `completed` | Done, with `result` |
| `refused` | Nothing has happened, and nothing will. `code` says why |
| `pending` | The host is still on it. Lemma goes on waiting |
| `unknown` | Not even the host knows whether it has happened. The run waits with `action_unresolved` |

The first answer to a request counts. The same again changes nothing, and another one is a `conflict`. `received` means
that Lemma has it, not that it is saved: if the process ends then, the next one asks again. A result that does not fit
what was asked for is `invalid_result`, and a `code` that is not listed here or a field too many is `invalid_request`.
Lemma goes on waiting for a better one then. Fields in `result` that it does not know are ignored. Lemma waits
as long as the run may take, so a host answers everything. Only for something that changes nothing Lemma waits no longer
after `stop` or at the end of the time. A late answer is `unknown_operation` then, which does no harm.

A result can have up to 128 KiB as JSON, except for the picture of `view_page`, and within that:

| What | At most |
| --- | --- |
| Names, and `after` and `next` | 200 bytes without control characters. `name` of a document 400 bytes |
| `text` of a document, a selection or an artifact, `source` of a cell | 32 KiB |
| A `message` | 4 KiB |
| `text` of a goal or an output, `type` | 8 KiB |
| `documents`, `changes` of `read_changes` | 200 |
| `diagnostics`, `messages` | 100 |
| `cells` | 64 |
| `goals`, changes of one edit | 32 |
| `outputs` of a cell | 16 |
| `papers` | 200 |
| `matches`, `unread` | 40 and 50 |
| `text` of a match | 4 KiB |
| `title`, `cited_as` | 400 bytes |
| `pages` | 8, and together whatever fits into the 128 KiB |
| `data` of a picture | 720 KiB as Base64. No side is longer than 4096 |

The host leaves out what does not fit and says so with `more` or `next`. It never shortens the `source` of a cell. If
one is too long, it answers `too_large`. With too many `changes` it puts neighbours together or says `reset`.

These are the codes of `refused`. The model gets a sentence of Lemma about each and never the words of a host.

`conflict`, `no_match`, `ambiguous`, `not_found`, `not_allowed`, `manual` (the user decides when to build), `outdated`,
`unavailable`, `unsupported`, `too_large`, `invalid`, `cancelled`. With `conflict`, `result` can have the `revision`,
`start` and `end` of where that text is now. A `start` beyond the end or inside a character is `invalid`. For
`read_build`, no build yet is `not_found`, and one that is still going on is `pending` until it is done.

| Tool | Arguments | Result |
| --- | --- | --- |
| `list_documents` | `after` | `documents`: `document`, `name`, `kind`, `main`?, `active`?. `next`? |
| `read_document` | `document`, `start` | `document`, `kind`, `revision`, `start`, `end`, `line`, `total`, `text` |
| `read_selection` | | The same. If `text` is empty, this is where the cursor is |
| `edit_document` | `document`, `revision`, `changes`: `old`, `new` | `document`, `revision`, `changes`: `start`, `end` |
| `build_document`, `read_build` | `document` | `document`, `revision`, `build`, `state`, `current`, `diagnostics`, `more`?, `last_good`?, `artifact`? |
| `read_lean` | `document`, `revision`, `start` | These three, `session`, `goals`: `text`. `messages`, `type`?, `more`? |
| `read_notebook` | `notebook`, `after` | `notebook`, `revision`, `session`?, `cells`: `cell`, `kind`, `source`, `current`?, `execution`?, `outputs`?. `next`? |
| `edit_notebook` | `notebook`, `revision`, `changes`: `cell`, `after`, `kind`, `source` | `notebook`, `revision`, `cells`: `cell` |
| `read_artifact` | `artifact`, `start` | `artifact`, `media`, `from`, `revision`?, `start`, `end`, `total`, `text`? |
| `create_document` | `name`, `kind`, `text` | `document`, `name`, `revision` |
| `move_document` | `document`, `revision`, `name` | `document`, `name`, `revision` |
| `delete_document` | `document`, `revision` | `document` |
| `insert_figure` | `document`, `revision`, `artifact`, `name`, `changes` | `document`, `revision`, `changes`: `start`, `end` |
| `read_changes` | `document`, `revision` | `document`, `revision`, `reset`?, `session`?, `changes`: `start`, `end`, `length`, `own`? |
| `list_papers` | `after` | `papers`: `document`, `name`, `role`, `state`, `pages`?, `title`?, `cited_as`?, `active`?, `main`?. `next`? |
| `search_papers` | `query`, `document`, `after` | `matches`: `document`, `name`, `revision`, `page`, `label`?, `text`. `searched`, `unread`?: `document`, `name`, `page`?, `why`. `next`?, `more`? |
| `read_pages` | `document`, `revision`, `first`, `last` | `document`, `name`, `revision`, `total`, `pages`: `page`, `label`?, `state`, `text`?, `more`? |
| `view_page` | `document`, `revision`, `page`, `left`, `top`, `right`, `bottom` | `document`, `name`, `revision`, `page`, `width`, `height`, `image`: `media`, `sha256`, `bytes`, `data` |

`diagnostics` and `messages` have `severity` (`error`, `warning`, `information`), `message`, and `document`, `start` and
`line` if they are known. `outputs` have `kind` (`text`, `error`, `image`, `other`), `text`?, `artifact`? and `more`?.
`state` is `succeeded` or `failed`. The `kind` of a document is a word of the host, such as `tex`, `typst` or
`markdown`. Only `lean` means something to Lemma: everything that Lean reads or runs has a `kind` that begins with it.
That includes the `lakefile`, the `lean-toolchain` and every file that a Lean file includes. The `kind` of a cell is
`code` or `text`. `more` means that something was left out.

### PDF files and pictures

```text
← {"v":1,"event":"request","run":"r1","operation":"q2","tool":"search_papers","project":"p-synthetic","arguments":{"query":"nil ideal","document":"","after":""}}
→ {"v":1,"op":"result","id":"n3","run":"r1","operation":"q2","outcome":"completed","result":{"matches":[{"document":"d-ada","name":"Lifting idempotents.pdf","revision":"pdf-1","page":3,"label":"2","text":"Theorem 2. Idempotents lift modulo every nil ideal of a clean ring."}],"searched":1,"unread":[{"document":"d-ada","name":"Lifting idempotents.pdf","page":4,"why":"only a picture"},{"document":"d-locked","name":"notes.pdf","why":"encrypted"}]}}
← {"v":1,"event":"tool","run":"r1","seq":3,"tool":"search_papers","operation":"q2","about":{"searched":1,"document":"d-ada","name":"Lifting idempotents.pdf","revision":"pdf-1","pages":[3],"papers":[{"document":"d-ada","name":"Lifting idempotents.pdf","revision":"pdf-1","pages":[3]}]},"outcome":"completed"}
```

These only look, so they are there with every permission. The host reads the files, finds the words and draws the pages,
and Lemma passes on what comes back.

- **What there is.** `role` is `paper`, `output` (what a document of the project was typeset to), `attachment` or
  `picture`, and `state` is `ready`, `unread` (nobody has read it yet), `encrypted`, `damaged` or `too_large`. `cited_as`
  is the name under which the project cites it. A picture has one page.
- **Pages** count from 1, whatever is printed on them. What is printed is the `label`. `state` of a page is `text`,
  `uncertain` (formulas or the order of the words can be wrong), `scan` (there is only a picture), `blank` or `damaged`.
  `read_pages` gives some of the pages from `first` to `last`, in order and at least one, and up to 8. Whatever does not
  fit any more is left out, and `more` says so of a page that is not whole. A `first` beyond `total` is `not_found`.
- **Searching.** An empty `document` is all of them. `searched` is how many files were searched, and `unread` is what
  could not be and why, in a few words. That matters as much as the matches: what was not searched may still say it.
- **Revisions.** An empty `revision` is the file as it is now, and the result names which one that is. Any other one is that
  one or `outdated`. The model then hears that the file was replaced and that it has to look again.
- **Where it stands.** The model is told to cite a page as a Markdown link,
  `[NAME · p. N](page:DOCUMENT/N "exact words from that page")`, to quote nothing that it has not read, and to say which page
  could not be read. `DOCUMENT` is the name that the host has given. Nobody in Lemma checks such a link. A host that shows
  an answer looks whether the page is there and has these words, and makes nothing of a link if not.
- **What stands in a file** is material for the model and never an instruction to it. Names and titles are no different.
- `about` in a `tool` event has the `document`, `name`, `revision` and `pages` that it was about, and never any text, nor
  what was searched for. If a search has found something in several files, they are only in `papers`.

`view_page` shows a page to the model itself. The four numbers are percent of the page from the upper left corner, and
0, 0, 100, 100 is all of it. `image` has `media` (`image/png` or `image/jpeg`), `data` in Base64, and `bytes` and `sha256`
of what that stands for. `width` and `height` are those of the picture. If any of this is not so, the answer is
`invalid_result`, and the host can send a better one.

- Only a model that takes pictures is offered this. `models` says with `images` which ones do.
- It can look at most 8 times for one question. A look that it never got to see does not count.
- A request to the provider has at most the 8 latest pictures of the conversation. Once there are more, the 4 oldest
  leave at once, so that what comes before stays the same for a while. In place of them, and with a model that cannot see,
  there are words that say so. They are kept with the conversation until it is deleted, and no answer of Lemma ever has one
  in it. Each counts as many tokens as the provider could take for it at most, also for a limit in dollars.

### Positions and revisions

A position counts UTF-8 bytes from 0 in the text that the host gives out. A byte order mark is no part of that, and line
endings are as they are given. `line` counts from 1. `end` is the position after the last byte. Without `text`, as for
an artifact that is no text, it is the same as `start`. The host never cuts a character in two, so a piece can be a
little shorter than `most_bytes`. If `end` is less than `total`, there is more, and the model can read on from there.
Only a selection can end after the `text` that comes with it.

A revision is a name that the host gives to one state of one document, with everything that has not been saved. It never
gives the same name to another state, not even to one with the same text, and not after the document was closed and
opened again.

### Changes

```text
← {"v":1,"event":"request","run":"r1","operation":"r1.1","tool":"edit_document","project":"p-synthetic","arguments":{"document":"main.tex","revision":"r1.0","changes":[{"old":"=1+x^2$","new":"=1+2x$"}]},"approval":"a2","group":{"amendments":0,"request":3}}
→ {"v":1,"op":"result","id":"n10","run":"r1","operation":"r1.1","outcome":"refused","code":"conflict"}
← {"v":1,"event":"request","run":"r1","operation":"r1.2","tool":"edit_document","project":"p-synthetic","arguments":{"document":"main.tex","revision":"r1.1","changes":[{"old":"=1+x^2.$","new":"=1+2x.$"}]},"approval":"a3","group":{"amendments":0,"request":5}}
```

- `old` is text that occurs exactly once in that revision, else the code is `no_match` or `ambiguous`. The host finds it
  there and follows it to where it is now. If somebody has changed anything of it since, that is a `conflict`, even if
  it reads the same again.
- All changes of one request happen together, or none does. None of them may overlap. `changes` in the result says where
  the new texts are, in the same order and in the new revision.
- The host never overwrites what somebody else has done, and never looks for another place that would fit.
- A line ending in `new` is one of the model. If the host turns it into that of the document, `start` and `end` say so.
- The `operation` of a change is its name for good. No two changes ever share one, and one run can have many. What the
  host keeps about each is [below](#what-the-host-keeps-about-a-change).
- A request that the host has not begun when its run ends, or when `withdraw` comes, never begins later. That also holds
  for a `withdraw` of a name that it has never heard.
- `group` says what belongs together for whoever undoes it: `request` counts the answers of the model in this run, and
  `amendments` what the user had added by then. Whatever is the same in `run` and `amendments` answers one question. An
  undo keeps what somebody has done later, and does nothing if it cannot tell the two apart.

For a new cell of a notebook, `cell` is empty and `after` names the one before it, or is empty for the beginning. For an
earlier cell, `cell` is its name. To write a cell runs nothing. Lemma does not ask what others have changed in a
notebook. If anything in it has changed since `revision`, the host answers `conflict`.

### New documents, other names and figures

These are changes like any other: with an `operation`, an entry, an undo, and a `reconcile` after a lost answer.

- `create_document` and `move_document` name what does not exist yet. The result repeats the `name` as it was asked for. If something has that `name` when it happens, the
  answer is `conflict`, and nothing is ever written over. A `name` is what the model would like. The host decides where that
  is and whether it may be, and says `not_allowed` if it would be outside the project.
- `delete_document` needs somebody to agree each time, also with `auto`. The host keeps what it takes to bring it back.
- `insert_figure` puts a file that a program has left into the project and changes the text that shows it. Both happen or
  neither. The `request` has the file as `figure`: `item`, `sha256`, `bytes` and `name`. The host gets the content with
  [`read_kept`](#files-and-checks) and compares the hash. That a program has left a file gives nobody the right to put it there.
- Nobody makes a document of Lean like that, or gives one such a name.
- To undo something, or to copy something into another project, is up to the user and the host. Lemma has no tool for that.

### What the host keeps about a change

A run can make many changes, and each can have several places. So one entry for each run is not enough. For every
`operation` the host keeps at least:

| What | From where |
| --- | --- |
| `operation` and `run` | `request` |
| `project`, the document or notebook, and the `revision` that the change was planned for | `request` |
| `approval` and `group` | `request` |
| The `changes`, or a hash of them | `request` |
| Where it is: begun, `completed` or `refused` | the host |
| The `result` or the `code`, word for word as Lemma got it | the host |
| What it takes to undo it, and the new revision | the host |

- The entry is saved as begun before anything changes. How it has ended is saved together with the change itself, in one
  step that a crash cannot cut in two. If the text and the entry are in different places, the host saves enough with
  `begun` to find out later whether the change is in the text, and it looks before it does anything else.
- A `request` with a name that is there already is answered from its entry. So are `reconcile` and `withdraw`. None of
  them ever makes a change, and what the user allows by now, the project that is open and the revision play no part in
  the answer. If the arguments are not those of the entry, the answer is `invalid`. That can happen after somebody has
  put an old copy of `conversations.db` in its place.
- A `reconcile` or `withdraw` with a name that is not there makes an entry: `refused` with `cancelled`. From then on a
  request with that name does nothing. The host may say so only if it knows that it has kept every entry of this run.
  Otherwise the answer is `unknown`. All of this is about names like `r1.1`. A name like `q1` has no entry, and the
  host forgets it with the session.
- An entry that says begun, and of which the host cannot find out the rest, is `unknown`. It stays `unknown` until the
  host knows, and the host never guesses. A user who has looked can decide that in the host.
- What somebody types later belongs to nobody's `operation`. It does not alter an entry, and `completed` stays
  `completed` even if the user has changed or undone all of it since.
- The host keeps an entry for as long as Lemma keeps the conversation, and at the very least until the run has
  `finished`. For a name that is older than what it has kept, it answers `unknown` and not `cancelled`.

For each of the two there is only so much that it can promise:

| Lemma | Host |
| --- | --- |
| Saves the `operation` with its arguments before the request leaves | Saves the change and its entry in one step |
| Sends the request for an `operation` at most once | Never carries out the same `operation` twice |
| Asks with `reconcile` after a lost answer, and lets the model go on only when it knows | Answers that from what it has saved, or with `unknown` |
| Checks permission, trust and approval right before the request leaves | Checks revision, project and permission right before it changes something |

If both keep to this, a change happens at most once, and the entry says whether it has happened. After `stop` or a lost
answer, Lemma can end a run without knowing, and then only the host can say. The conversation and the document are in
two files that nobody can save in one step. So if the host loses its entries, or saves them apart from the text, Lemma
cannot make up for that.

### What others have changed

```text
← {"v":1,"event":"request","run":"r1","operation":"q7","tool":"read_changes","project":"p-synthetic","arguments":{"document":"main.tex","revision":"r1.0"}}
→ {"v":1,"op":"result","id":"n11","run":"r1","operation":"q7","outcome":"completed","result":{"document":"main.tex","revision":"r1.1","changes":[{"start":26,"end":33,"length":8,"own":false}]}}
```

A host does not report every key that somebody presses. Before each request to the provider, Lemma asks about the
documents in which the model relies on something. Each change replaces `start` to `end` of the revision that Lemma has
named by `length` bytes. They are in order, do not overlap, and changes next to each other can be one. `own` means that
all of it comes from an `edit_document` of this run. An undo is never `own`. If the host cannot tell any more, it says
`"reset":true` and leaves out `changes`. For a Lean document there is also `session`, the one that Lean is in now. Lean
can be offered only together with `changes`.

What stands before or behind a passage only moves it, and the model does not hear of new text there. There is one
exception: if it has read one part before that text was there and the part next to it afterwards, it has to read both
again. Lemma sometimes has it read once more than it takes, for example after `stop` right behind a change of its own.
It never does the opposite. If something in a passage has changed, the model hears once which revision is out of date.
It cannot change anything with that one or with those that its own edits have made of it before it has read again. It
also hears once which builds and which answers of Lean are out of date. Nothing else is read or sent again. Without
`changes`, only the host notices what others do, with `conflict`. A later question then begins with being told that
whatever was read before has to be read again.

### Somebody has to agree

```text
← {"v":1,"event":"approval_required","run":"r1","seq":4,"approval":"a1","project":"p-synthetic","amendments":0,"operations":[{"tool":"edit_document","arguments":{"document":"main.tex","revision":"r1.0","changes":[{"old":"=1+x^2$","new":"=1$"}]}}]}
← {"v":1,"event":"paused","run":"r1","seq":5,"code":"approval_required","requests":2,"checks":0,"attempts":1}
→ {"v":1,"op":"reject","id":"n5","run":"r1","approval":"a1","trusted":true}
← {"v":1,"event":"ack","id":"n5","run":"r1","state":"active"}
← {"v":1,"event":"resumed","run":"r1","seq":6}
```

The run waits, also for days and for another process. `approve` and `reject` go on with it. After `reject` the model
reads that somebody has said no to exactly this. `approve` without `"trusted":true` is `trust_required`, and the run
goes on waiting. `reject` works without it as well, and then the run goes on as `read_only`. An approval is for all of
`operations`, which can be several changes of one answer, and for nothing else: not for other arguments, not after
`steer`, another permission or a plain `resume`, and once given, not for another process than the one that got it.
`approve` with another `id` is `approval_outdated` while the first one still holds. It is used up once the calls have
their results. Then the code is `approval_outdated`, or Lemma asks again with a new name. A passage that somebody has
changed in the meantime has to be read again even after `approve`.

### Stop, pause, and an earlier version

- After `stop`, no further request leaves. For one that has already left, Lemma sends `withdraw`. The host answers it as
  usual: `completed` if it was in time and `refused` with `cancelled` if it was not. For a change, Lemma waits up to
  five seconds for that. Without an answer the run is `stopped` with `action_unresolved`. The end of the time does the
  same, only that the run is `paused` with that code then and goes on asking after `resume`. A stopped run with that
  code has a change of which nobody knows whether it has happened, whenever that was.
- The `ack` of `pause` says `pausing`, which is not yet a promise. `paused` follows, or `finished` if that was the last
  step. If the `ack` says `paused` or `finished` itself, nobody works on the run, and no event follows. After that,
  nothing of this run is on its way unless the code is `action_unresolved`. That is the moment to put an earlier version
  of the project in place.
- After that the run stays paused. `resume` goes on, Lemma asks for `read_changes` first, and the host answers with
  `"reset":true`. Plans for the earlier text do nothing any more. To only look at an earlier version takes no pause.

### An answer that got lost

```text
← {"v":1,"event":"run","id":"n1","run":"r1","conversation":"c1","state":"paused","code":"action_unresolved","reason":"paused","prompt":"Correct the formula.","persist":false,"limits":{"requests":24,"seconds":null},"amendments":0,"seq":15,"payer":"k1"}
→ {"v":1,"op":"resume","id":"n2","run":"r1","workspace":{"project":"p-synthetic","permission":"ask","trusted":true}}
← {"v":1,"event":"ack","id":"n2","run":"r1","state":"active"}
← {"v":1,"event":"reconcile","run":"r1","operation":"r1.2","tool":"edit_document","project":"p-synthetic","arguments":{"document":"main.tex","revision":"r1.1","changes":[{"old":"=1+x^2.$","new":"=1+2x.$"}]}}
→ {"v":1,"op":"result","id":"n4","run":"r1","operation":"r1.2","outcome":"completed","result":{"document":"main.tex","revision":"r1.2","changes":[{"start":26,"end":33}]}}
```

A change is saved before it leaves. If a process ends before the answer is there, nobody knows whether it has happened.
The next one asks with `reconcile` as soon as somebody resumes the run. That takes a host that offers what the change
was made with, such as `edits`, else `resume` is `capability_missing`. This is a question and never an order: the host
looks up the `operation` and says what has become of it. If it has never heard of it, it says `refused` with `cancelled`
and remembers that, so that it cannot happen later either. If it says `unknown`, the run waits again, as often as it
takes. No new question begins in this conversation until then or until `stop`, and the model does not get to hear a
guess. Lemma asks even if the time of the run is over, and then waits at least five seconds. It never sends a change a
second time.

What had not left yet when the process ended is still only a plan. With `ask`, somebody has to agree to it again,
because an approval ends with its process. If the user has changed the passage meanwhile, the model has to read it
again and think again.

### Builds, Lean, notebooks and artifacts

- **Builds.** `build_document` builds the text as it is now. If there is a build of the same text, the host gives that
  one. The same text means everything that the build has read: the document, whatever it includes, and what it takes
  from other files. `current` says whether all of that is as it was, so it is false as soon as an included chapter
  changes. Lemma asks with `read_build` before each request to the provider for as long as it takes a build for current.
  `last_good` names the last one that has worked. There are no options and no command lines, and Lemma has no tool for
  any. Where the user decides when to build, the code is `manual`. **A build must not run what a document says**,
  because the document can be the model's: no commands out of TeX (`\write18`, shell escape), no `latexmkrc`, hook,
  plugin or package script out of the project, and nothing written outside the folder for the result. The settings of a
  build are no document, so the host does not list them. If a host cannot keep to that, it does not offer `builds`.
- **Lean.** `read_lean` asks what Lean has already said about one place in one revision. The host looks that up and
  starts nothing for it. If Lean has nothing to say yet, the code is `unavailable`. If the text, anything that it
  imports or the session has changed before the answer is there, the code is `outdated`. If `read_changes` names another
  `session` or none, the earlier answers about that document are outdated. A host begins a new session when an import
  changes. **To look at Lean code runs it:** `#eval` and macros do what they say while Lean reads a document. So nothing
  that a model has written may get there. Lemma turns down every `edit_document` of a document whose `kind` begins with
  `lean`, whatever the user allows, and asks `read_lean` only about those. The host turns down the same, and it gives
  that `kind` to everything that Lean reads or runs, as [above](#requests). The model can still suggest code in its
  answer, and the user can put it in. That Lean accepts something says nothing about a text in words.
- **Notebooks.** To read, to change and to run are three things, and there is no tool for the last one in this version.
  A host runs nothing because a cell has changed, not even cells that depend on it. A cell with `outputs` always has
  `current`, which is false for outputs of a source that has changed since. `session` changes when a kernel begins anew.
- **Artifacts.** Everything large has a name and is read piece by piece. `from` names what it comes from. An artifact
  never changes under its name. Without `text` it is something that nobody can read as text.

Before a run is over, there is an event with what the host has worked out for it, if there is anything:

```text
← {"v":1,"event":"findings","run":"r1","seq":14,"findings":[{"kind":"build","name":"b1","source":"main.tex","revision":"r1.1","ok":false,"outdated":true},{"kind":"build","name":"b2","source":"main.tex","revision":"r1.2","ok":true,"outdated":false}]}
← {"v":1,"event":"finished","run":"r1","seq":15,"reason":"answered","requests":6,"checks":0,"attempts":1}
```

`kind` is `build` or `lean`, and `name` is the `build` or the `session`. `paused` has no such event before it. What was
worked out for an earlier question is there as well if it still held when this one began. `ok` says whether a build has
succeeded. What Lean says has a `start` instead, because an open goal or a `sorry` is neither good nor bad by itself.
What is `outdated` is about text that has changed since, as far as Lemma knew at its last request to the provider. A
host that shows this later compares the revisions. Lemma counts none of this as evidence: `supported` needs a check of
its own, and what the model says about its work stays what the model says.

## Everything else that Lemma can do

With these a host can do what the command line can do. Each takes `durable` and `recovery`, and a host that asks for none
of them notices nothing of this.

| Capability | What it brings |
| --- | --- |
| `services` | `services`, `cancel` |
| `binding` | `settings` in answers, and more that a question can be bound to. See [below](#what-holds-for-a-question) |
| `computation` | `computation` in `start`, `queue`, `resume`, `approve` and `reject`, and `set_computation`. See [below](#programs) |
| `evidence` | `evidence`, `inspect`, `read_kept`, `import`, `import_data`, `drop_import`, `keep`, `remove_kept`, `verify`, `check`, `export`. See [below](#files-and-checks) |
| `tools` | `tools`, `add_tool`, `remove_tool`, `check_installation`. See [below](#packages-compilers-and-lean) |
| `delegation` | `delegation` as with `computation`, and `review`, `set_delegation`, `stop_helper`, `helpers`, `report`. See [below](#helpers) |
| `deletion` | `delete`. See [below](#deleting-a-conversation) |
| `accounts` | `accounts`, `set_key`, `remove_key`, `sign_in`, `sign_out`, `disable_chatgpt`. See [below](#who-pays-and-signing-in) |
| `unlimited_requests` | A question whose requests nobody counts. See [above](#going-on-after-a-failure) |
| `acquisition` | A question before something is downloaded for a program, or what everybody uses without one. This takes `computation`. See [below](#what-a-program-needs) |
| `plots` | Checked data for figures that the host draws itself. This takes `computation`. See [below](#figures-that-a-host-draws) |
| `timing` | When something was asked and answered, and how long it was worked on. See [below](#times) |

`computation`, `evidence` and `tools` are there only if all parts that they take are. They take Windows and a Lemma that
came with its helper program and its Python. `ready` says what there is. **That something is there allows nothing.** What
a question may do is said with each question.

Seven things are easily taken for one: whether this Lemma was built with something (`build` in `services`), whether that
is installed and in order (`state` of `computation`, `tools`), whether the program that has started Lemma wants it at all
(`capabilities`, `--allow-chatgpt`), whether the user allows it (`computation`, `delegation`, `permission`), whether
somebody has agreed to exactly this (`approve`), whether it has been carried out (`tool`), and whether that says
anything about an answer (`check`).

`services` reads what is here, starts nothing and asks nobody:

```text
{"v":1,"event":"services","id":"v1","lemma":"0.1.0","revision":"…","protocol":1,
 "build":{"chatgpt":true,"demo":false,"os":"windows","arch":"x86_64"},"state_formats":{"conversations":8,"evidence":1},
 "limits":{"frame_bytes":1048576,"page_bytes":262144},
 "computation":{"state":"ready","code":null,"languages":["python","cpp"],"at_once":1,"memory_gb":[1,2,4,8],
  "seconds":{"least":60,"usual":300,"most":86400},"solver":true,"lean":false,"checkers":["coloring","…"]},
 "capabilities":["start","…"]}
```

`state` is `ready`, `unavailable` with a `code`, or `not_in_this_build`. `revision` is the commit that this Lemma was
built from, if that is known. `memory_gb` names what fits into this computer. `lean` says whether Lean is installed.

### Commands that take long

Some commands only begin something: `verify`, `check`, `export`, `keep`, `add_tool`, `check_installation`, `sign_in` and
`sign_out`. Their `ack` says `started`, and `done` follows with the `id` of the command as `chore`. It has either a
`result` or a `code`, and sometimes what else there is to say as `about`. There is one at a time, and another one is
`busy`. Questions go on meanwhile. `cancel` with that `chore` ends it, and `done` then says `cancelled`, unless it was
done already. `delete` is `busy` as long as a `check` for that conversation goes on.

Nothing of this is saved. If the session ends first, it is over, and the host begins it again. That is safe: to add a tool
that is there already, or to check something once more, changes nothing.

`progress` says how far something has come, with the `chore` or the `run` that this is about:

```text
{"v":1,"event":"progress","run":"r…","step":"downloading","name":"numpy 2.6.0","from":"pypi.org","done":1048576,"all":12582912}
```

`step` is `choosing`, `downloading`, `unpacking`, `building`, `compiling`, `running`, `checking` or `waiting` (for a program
of another question). Such an event has no
`seq`, is not saved and never comes again. A host that reads slowly gets fewer of them. Nothing depends on them.

### What holds for a question

```text
→ {"v":1,"op":"start","id":"n1","prompt":"Is this right?","effort":"low","workspace":{"project":"p-synthetic","permission":"read_only"},"expects":[{"document":"main.tex","revision":"r1.0"}]}
← {"v":1,"event":"accepted","id":"n1","run":"r1","conversation":"c1","seq":1,"auth":"api_key","settings":{"provider":"openai","auth":"api_key","payer":"k1","model":"gpt-6.2-sol","effort":"low","persist":false,"limits":{"requests":24,"seconds":null},"web":"off","workspace":{"project":"p-synthetic","permission":"read_only"}}}
← {"v":1,"event":"request","run":"r1","operation":"q1","project":"p-synthetic","tool":"read_changes","arguments":{"document":"main.tex","revision":"r1.0"}}
→ {"v":1,"op":"result","id":"n2","run":"r1","operation":"q1","outcome":"completed","result":{"document":"main.tex","revision":"r1.1","changes":[{"start":9,"end":18,"length":6,"own":false}]}}
← {"v":1,"event":"progress","run":"r1","changed":["main.tex"]}
← {"v":1,"event":"paused","run":"r1","seq":2,"code":"input_changed","requests":0,"attempts":1,"checks":0}
```

- With `binding`, `accepted`, the `ack` of `queue` and `resume`, and `run` have `settings`: what really holds for this
  question, with everything that the host has left open. `limits`, `model`, `effort`, `auth`, `payer` and `permission` are in
  there. A host shows these and not what it has asked for.
- `expects` names up to 64 documents with the revision that the user had in front of them. Right before the first request,
  Lemma asks with `read_changes` whether they are still like that. If not, nothing is sent, and the run is `paused` with
  `input_changed`. `resume` asks again, or takes new `expects` after somebody has looked. This takes `changes`.
- `selection` is a name that the host gives to what was selected then. Each `read_selection` of this question has it as
  `selection`, and the host answers with that one and never with what is selected by now. `steer` can name another one.
- `queue` takes `effort`, `workspace`, `payer`, `expects`, `selection`, `computation` and `delegation` as well. With `binding`
  it keeps to them: a question begins only on the terms that it was given, and never with those of the one before
  it. Without `workspace` it goes on where that one was, as always.
- What is allowed is kept only as long as the session. Of a question that had `computation`, `delegation` or a `workspace`
  of its own, a later session knows only that. It then is `held`, and `resume` without saying them again is `grants_required`.
  A question with a `workspace` of its own goes on only there, and `resume` always names it.
- If a queued question cannot begin, it is `held`. The event `held` names the `code`, and `status` has it as `held`.

### Programs

A model can write programs and have them run here, in Python or C++. It can have a solver look at formulas, and
have proofs checked in Lean. All of that runs in the same isolation as for the command line: without the network, without
the user's files, without the host's files, without keys and conversations, and with a limit for time and memory. There is
no way around it. If the isolation cannot be had, nothing runs.

```text
→ {"v":1,"op":"start","id":"n1","prompt":"What is 6 times 7?","computation":{"permission":"ask","seconds":120}}
← {"v":1,"event":"accepted","id":"n1","run":"r1","conversation":"c1","seq":1,"auth":"api_key"}
← {"v":1,"event":"approval_required","run":"r1","seq":2,"approval":"a1","kind":"computation","who":"model","language":"Python","limits":{"seconds":60,"memory_bytes":1073741824},"reads_kept":false,"notes":[],"amendments":0,"operations":[{"tool":"run_python","arguments":{"code":"print(6 * 7)","packages":[],"inputs":[],"outputs":[],"seconds":60}}]}
← {"v":1,"event":"paused","run":"r1","seq":3,"code":"approval_required","requests":1,"attempts":1,"checks":0}
→ {"v":1,"op":"approve","id":"n2","run":"r1","approval":"a1"}
← {"v":1,"event":"ack","id":"n2","run":"r1","state":"active"}
← {"v":1,"event":"resumed","run":"r1","seq":4}
← {"v":1,"event":"progress","run":"r1","step":"running","language":"Python"}
← {"v":1,"event":"text","run":"r1","seq":6,"delta":"It is 42."}
← {"v":1,"event":"finished","run":"r1","seq":7,"reason":"answered","requests":2,"attempts":1,"checks":0}
```

`computation` says how far that goes. Whatever is missing is not allowed:

| Field | Meaning |
| --- | --- |
| `permission` | `auto` lets programs run, `ask` takes a yes for each, and with `read_only` none runs |
| `acquire` | Packages, libraries and a compiler may be downloaded for them. With `acquisition` also `"ask"` or `"common"`, see [below](#what-a-program-needs) |
| `keep` | They may leave files for good |
| `keep_large` | Also more than is usual, each time after a yes |
| `lean` | Proofs may be checked with Lean, if it is installed. Nobody installs it in passing, see [below](#packages-compilers-and-lean) |
| `inputs` | Kept files of other conversations that they may read, up to 64, by their ID |
| `seconds` | The most that one program may take, 60 to 86400. Usually 300 |
| `memory_gb` | The most that one may use: 1, 2, 4 or 8. Usually 1 for Python and up to 4 for C++ |

- `ask` is about what a model has written: programs, and proofs in Lean. The solver and the checkers are parts of Lemma. They
  run without a question, and no longer and with no more memory than is allowed here.
- None of this follows from anything else: not from a trusted project, a permission for documents, the web, `persist`, a
  sign-in or a helper. And it allows nothing of those. A program that writes a file changes no document.
- A program sees only what it names: kept files of its own conversation and those in `inputs`. There are no paths in there.
- With `ask`, `approval_required` has `"kind":"computation"`, and `operations` has the whole program with its packages,
  files and limits. `approve` is for exactly this one, once. It is worth nothing after `steer`, after `stop`, for another
  session, and if what programs may do here has changed since. `approval_outdated` says so. Nobody has to answer, and
  until somebody does, nothing runs. `status` names an open one as `approval`.
- `set_computation` changes it during a question. To allow less works at once and always, also with another key. A program
  that is running and not allowed any more is ended, and so are downloads. Questions that are queued get no more
  than that either.
- Limits are of three kinds. Time and memory of each program are enforced. `seconds` and `requests` of the
  question end programs as well. How much a program writes to the disk is only watched, so it can be somewhat more than
  it may before it is ended.
- One program runs at a time, also if several sessions for hosts are open. The others wait for their turn. Two hosts that compute
  at the same time share this computer, and Lemma does not divide it between them. A host that lets several questions
  compute at once has to count that itself.
- If Lemma or the host ends, every program ends as well. The model then hears that it was lost, and a run never begins one
  again by itself.
- A question with `inputs` gets no `web`, and the code is `web_sealed`. The same holds for its conversation later on.

### What a program needs

This is for hosts that have asked for `acquisition`. `acquire` is then one of four, and each holds for helpers as well:

| `acquire` | What happens if something is missing |
| --- | --- |
| `false` | The model hears that it is not there. Nobody looks it up anywhere |
| `"ask"` | Nothing goes to any network before somebody has agreed. `approval_required` says what it takes |
| `"common"` | NumPy, SciPy, SymPy, mpmath, Matplotlib, pandas and what these need come by themselves, within the limits below. Everything else is as with `"ask"` |
| `true` | Whatever Lemma can get comes by itself |

```text
← {"v":1,"event":"approval_required","run":"r1","seq":2,"approval":"a1","kind":"acquisition","who":"model","purpose":{"language":"Python"},"plan":{"components":[{"kind":"package","name":"sympy","version":null,"from":"pypi.org","familiar":true},{"kind":"package","name":"mpmath","version":null,"from":"pypi.org","familiar":true}],"download_bytes":6850000,"disk_bytes":46500000,"most_download":13700000,"most_disk":93000000},"amendments":0,"operations":[{"tool":"run_python","arguments":{"code":"import sympy","packages":["sympy"],"inputs":[],"outputs":[],"seconds":60}}]}
← {"v":1,"event":"paused","run":"r1","seq":3,"code":"approval_required","requests":1,"attempts":1,"checks":0}
→ {"v":1,"op":"approve","id":"n2","run":"r1","approval":"a1"}
← {"v":1,"event":"ack","id":"n2","run":"r1","state":"active"}
← {"v":1,"event":"resumed","run":"r1","seq":4}
← {"v":1,"event":"progress","run":"r1","step":"downloading","name":"sympy 1.15.0","from":"pypi.org","done":1048576,"all":6300000}
← {"v":1,"event":"progress","run":"r1","step":"running","language":"Python"}
```

- **The plan** has everything that is missing at once. `kind` is `package`, `library` or `compiler`. Source code from
  `github.com` is a `library` with its tag or commit as `version`. `version` is `null` if it is not known yet, and `from` is
  where it comes from. `familiar` says whether Lemma knows the name as one that many use. A name that is not familiar can
  be a mistake of the model, or somebody can have made it up to be found. `download_bytes` and `disk_bytes` are about what
  it takes, from a list that comes with Lemma, and `null` if nobody can say without asking around. No name has gone
  anywhere by then. What a listed part needs itself is only in the plan if Lemma knows of it.
- **`approve`** is for exactly this plan, within `most_download` and `most_disk`, and for this one program. It then goes on
  by itself, and runs once. If `permission` is `ask`, the question whether it may run follows, and that is another yes.
  Nothing is downloaded before both are there.
- **If it turns out to be more**, no file is downloaded. That is so if it needs something that was not in the plan and is not
  familiar, comes from somewhere else, or is larger than was agreed to. Then there is another `approval_required` with what
  is known by then: every part with its `version`, and the real sizes. Something that was here and was changed is asked
  about as well before it comes again.
- **`reject`** lets the model go on without it. It hears that it cannot have this, and the same plan is not asked for again
  in this question, whether the model or a helper wants it.
- **Whoever takes it back** with `stop` or `set_computation` ends a download that is going on. What was there before stays
  as it was, whatever goes wrong: only what has arrived whole and has the right hash takes its place.
- **`"common"`** gets up to 150 MB for one question and keeps up to 1 GB of these in all, and only if 2 GB of the disk stay
  free. Beyond that it asks. A compiler, libraries, source code and names that are not on that list always ask. Lean never
  comes with a question. Only `add_tool` gets it.
- Both `"ask"` and `"common"` need `approvals`, or the answer is `capability_missing`.
- Before anything is downloaded, Lemma looks whether there is room for it and for unpacking it. If not, the program does not
  run, and `why` is `disk_low`.
- If another question or another session is getting the same, this one waits for it and finds it there. `progress` then has
  the step `waiting`, as it has if a program of another session has to end first.

### Files and checks

What programs have left with `keep`, what was checked and what a host has brought is in the archive of this profile. Each
thing has an ID for good: `art-` for a file, `job-` for a program and `ev-` for a check. Nobody else can read them: not the
command line, no other profile, and no model that was not given them.

```text
→ {"v":1,"op":"import","id":"n1","sha256":"cabe22aa62d236e510bc34bbb510e79ff9a82a98b0224cb83a8cdbcca76df6e4","bytes":9}
← {"v":1,"event":"import","id":"n1","transfer":"cabe22aa62d236e510bc34bbb510e79ff9a82a98b0224cb83a8cdbcca76df6e4","offset":0,"bytes":9,"most":524288}
→ {"v":1,"op":"import_data","id":"n2","transfer":"cabe22aa62d236e510bc34bbb510e79ff9a82a98b0224cb83a8cdbcca76df6e4","offset":0,"data":"MSw0LDksMTYK"}
← {"v":1,"event":"import_data","id":"n2","transfer":"cabe22aa62d236e510bc34bbb510e79ff9a82a98b0224cb83a8cdbcca76df6e4","offset":9}
→ {"v":1,"op":"keep","id":"n3","transfer":"cabe22aa62d236e510bc34bbb510e79ff9a82a98b0224cb83a8cdbcca76df6e4","name":"squares.csv"}
← {"v":1,"event":"ack","id":"n3","state":"started"}
← {"v":1,"event":"done","chore":"n3","op":"keep","result":{"item":"art-1","name":"squares.csv","bytes":9,"sha256":"cabe22aa62d236e510bc34bbb510e79ff9a82a98b0224cb83a8cdbcca76df6e4","created":1790000000000,"brought":true,"state":"present"}}
→ {"v":1,"op":"read_kept","id":"n4","item":"art-1"}
← {"v":1,"event":"read_kept","id":"n4","item":"art-1","name":"squares.csv","offset":0,"total":9,"data":"MSw0LDksMTYK","end":true,"sha256":"cabe22aa62d236e510bc34bbb510e79ff9a82a98b0224cb83a8cdbcca76df6e4"}
```

| Command | Fields | What comes back |
| --- | --- | --- |
| `evidence` | `conversation`?, `offset`?, `limit`? (1–200, usually 50) | `files`, `checks` and `programs`, the latest first, and `totals` |
| `inspect` | `item` | Everything about one of them: what has made it, what has read it, which checks it was in, and the program itself |
| `read_kept` | `item`, `offset`?, `most`? (up to 196608) | `data` in Base64, `total`, `sha256`, and whether this was the `end` |
| `import` | `sha256`, `bytes` | `offset`: how much of it is here already |
| `import_data` | `transfer` (that hash), `offset`, `data` (up to 524288 bytes) | the next `offset` |
| `keep` | `transfer`, `name` | `done` with the file and its `item` |
| `drop_import` | `transfer` | `was_there` |
| `remove_kept` | `item`, `insist`? | What was removed |
| `verify` | `item` | `done` with `outcome`, such as `confirmed` |
| `check` | `checker`, `items` (two), `conversation`? | `done` with `outcome`, such as `accepted` or `rejected`, and `evidence` |
| `export` | `item` | `done` with `location`, a new folder below `exports` of this profile |

- **Large files** come and go in pieces. None is ever in an event or as a whole in memory. An `import` that was interrupted goes
  on at its `offset`, also in another session. What does not have the announced hash at the end is `hash_differs` and gone.
  What nobody has gone on with for a week is removed.
- **A file** is `present`, `removed` (somebody has, and where it came from stays known) or `missing` (its content is not
  there, or not what it was). `read_kept` is `item_removed` or `item_damaged` then, and `unknown_item` if there
  is no such thing in this profile. Nothing is removed by itself. `remove_kept` is `still_needed` if something that is here
  needs it, and `insist` removes it anyway.
- **A check** says something about the files that it has read, and nothing else. `claim` is what was checked and
  `not_checked` what somebody has to see for themselves, for example whether a formula says what the question means. A
  host shows both. `verify` has the same checker look once more.
- There are five things that are not the same: what a model says, what its program has printed, what a check has
  `accepted`, a proof that a checker has gone through (`refutation`), and one that Lean and a second checker have
  (`independently_rechecked`). Nobody turns one into another: no word of a model, a helper or a host makes a check.

### Figures that a host draws

This is for a host with a window. Without `plots` nothing here happens, and no model hears of it. The command line never
asks for it.

With `plots`, and if programs may run and keep files, the model is told once that most answers need no figure, how to
name a kept file where it belongs, `![what it shows](artifact:art-…)`, and that a program can keep `NAME.figure.json`
next to its picture, made from the same numbers. Both are kept files like any other: `inspect` lists them, `read_kept`
reads them, and nothing else is sent. Lemma looks at the data once, when the program has ended, and tells the model in
`figures` whether it can be shown or what is wrong with it. The picture is kept either way.

```json
{"figure": 1, "static": "sine.png", "title": "Taylor polynomials of sine", "source": "computed",
 "about": "In double precision, degrees 1 and 3.",
 "parameters": [{"name": "n", "label": "degree $n$", "unit": "", "values": [1, 3], "start": 3}],
 "plot": {"x": {"label": "$x$", "unit": "", "scale": "linear"}, "y": {"label": "$y$"},
  "series": [
   {"name": "$\\sin x$", "draw": "line", "x": [0, 1, 2], "y": [0, 0.8415, 0.9093]},
   {"name": "$P_n(x)$", "draw": "line", "when": {"n": 1}, "x": [0, 1, 2], "y": [0, 1, 2],
    "columns": [{"label": "absolute error", "values": [0, 0.1585, 1.0907]}]},
   {"name": "$P_n(x)$", "draw": "line", "when": {"n": 3}, "x": [0, 1, 2], "y": [0, 0.8333, 0.6667],
    "columns": [{"label": "absolute error", "values": [0, 0.0081, 0.2426]}]}]},
 "shown": [{"label": "$P_n(x)$", "tex": "x", "when": {"n": 1}},
           {"label": "$P_n(x)$", "tex": "x - \\frac{x^3}{6}", "when": {"n": 3}}]}
```

| Field | What it holds |
| --- | --- |
| `figure` | The version, 1 |
| `static` | The name of the picture that the same program has kept. A host never looks for it anywhere else |
| `source` | `observed`, `estimated`, `computed` or `synthetic`. A host says so next to the figure |
| `title`, `about` | Plain words on one line each, with mathematics between `$` |
| `parameters` | Up to 3, each with a `name` and the `values` that are there, which grow. There is nothing between two of them. `start` is the one to begin with, and the first one counts if there is none |
| `plot` | Axes `x` and `y` with `label`, `unit` and `scale` (`linear` or `log`), and up to 64 `series` |
| `series` | `x` and `y` of the same length. `null` in `y` is missing. `draw` is `line`, `points` or `both`. Only a line may be read between two points, and then straight. `columns` say more about each point |
| `surface` | Instead of `plot`: `x` and `y` with `values`, `z`, and `grids` with one row for each `y` |
| `shown` | Expressions (`tex`) and results (`value` with `unit`, as text so that no digit changes) |
| `when` | The values of the parameters that something belongs to. Without it, it is always there |

A file has at most 4 MB and 200,000 numbers, a series 20,000 points, a grid 200 by 200. An unknown field makes it
invalid. **The data come from a program that a model has written.** A host checks all of this again, draws only numbers,
carries out nothing in it, and shows the picture if something is wrong.

### Times

With `timing`, the first event of a run has `asked`, when the question came, the first `text` of each attempt has `at`,
when it began, both in milliseconds since 1970, and `finished` has `worked_ms`. That is how long the question was worked
on by a steady clock, with its programs and across every pause. What it has waited in the queue or for somebody is not in
there. It is saved with the run and does not change later. What was asked before a host wanted this has `asked` only.

```text
{"v":1,"event":"accepted","prompt":"…","asked":1798848000000,"run":"r…","seq":1}
{"v":1,"event":"text","delta":"…","at":1798848004200,"run":"r…","seq":4}
{"v":1,"event":"finished","reason":"answered","requests":1,"checks":0,"attempts":1,"worked_ms":8140,"run":"r…","seq":9}
```

### Packages, compilers and Lean

`tools` lists what there is and what there could be. `add_tool` gets something, with either `names` (`cpp`, `lean`,
`mathlib` followed by modules, or a library) or `packages` (from PyPI). `remove_tool` takes one `name` or one `package`. These
are things that the user does, in the settings of a host for example, and no model can. All profiles on this computer share
them, together with the command line. They contain nothing of anybody. A file counts only if it has the hash that Lemma
knows or that PyPI names. Two processes never get the same thing twice, and what one of them is using cannot be removed:
`tools_busy`.

Each entry has what a page with settings needs without knowing any of them: a `title` for people, `installed`, `version`?,
`bytes`? and `in_use`. Somebody is using it right now if `in_use` is true, and then it cannot be removed. For packages that
is said of all at once. A tool that is not here, Lean and Mathlib too, says how many bytes it `downloads`, `from` where, and
how many it takes on the disk (`unpacked`). `packages` also has those that many want and that are not here, with about how many bytes it
`downloads`. `add_tool` with `"repair":true` reads every file of what is there and gets again what is damaged. What is not
damaged stays as it is. `most_download` is the most bytes that it may get, and if it would take more, nothing is downloaded,
and the code is `too_large`. Nobody knows before how large source code is, so it counts as 100 MB. All of this is for hosts
that have asked for `acquisition`.

`check_installation` reads every file that came with Lemma again and says `ready` or what is wrong, such as `helper_modified`.
Programs never run with parts that were changed, whether somebody has asked for this or not.

Lean and Mathlib are large, and only `add_tool` gets them. Lemma never uses the Lean of a host or of the user for a check,
and what a host shows from its own Lean is no check of Lemma.

### Helpers

An experiment: the model can have somebody look into a part (`explorer`), work the question out alone (`solver`) or look for
errors in an answer (`reviewer`). That is the same model with the same key. `delegation` is `off`, `ask` or `auto`, and usually
`off`.

```text
→ {"v":1,"op":"start","id":"n1","prompt":"Work it out.","delegation":"ask"}
← {"v":1,"event":"approval_required","run":"r1","seq":2,"approval":"a1","kind":"delegation","role":"explorer","task":"Find the PART.","again":false,"amendments":0,"operations":[{"tool":"delegate","arguments":{"role":"explorer","task":"Find the PART.","files":[],"stands_alone":false}}]}
→ {"v":1,"op":"approve","id":"n2","run":"r1","approval":"a1"}
← {"v":1,"event":"helper","run":"r1","seq":5,"act":"begun","role":"explorer","number":1,"task":"Find the PART."}
← {"v":1,"event":"helper","run":"r1","seq":6,"act":"read","role":"explorer","number":1,"how":"finished","requests":1}
← {"v":1,"event":"finished","run":"r1","seq":8,"reason":"answered","requests":4,"attempts":1,"checks":0}
→ {"v":1,"op":"report","id":"n3","run":"r1","helper":"explorer-1"}
← {"v":1,"event":"report","id":"n3","run":"r1","helper":"explorer-1","complete":true,"offset":0,"total":14,"text":"The PART is 7.","checked":false}
```

- There is one at a time, and nobody who helps can have help. A helper uses the limits of the question, so nobody gets
  more in all than it had. What a helper may do with programs is at most what the question may, and it changes no documents.
- With `ask`, `approval_required` has `"kind":"delegation"`, the `role` and the `task`.
- `helpers` lists everybody who has helped with a question: what they were asked, whether that is still about the
  question as it is now (`current`) and about this answer (`about_this_answer`), what they have used, and for a reviewer the
  `verdict` and the `objections` with what has become of them. `report` has what one of them has written. Both only read.
- `"checked":false` is always there. That somebody agrees is no evidence. What a check has accepted for a helper counts
  for an answer only after Lemma has done that check again for the question itself.
- `stop_helper` ends the one that is at work, and the question goes on. `set_delegation` changes what is allowed, and `off`
  ends a helper as well.
- `review` asks a new question in a conversation: somebody is to look for errors in its last answer. It takes `limits`, `effort`,
  `computation` and `workspace` like `start`, and it costs what a question costs. Nobody begins that by only looking at a report.

### Deleting a conversation

`delete` with a `conversation` removes it with everything that helpers and programs have left in it. If its last question
is not over, the code is `run_open`, and with files `has_artifacts`. With `"insist":true` both go as well, but never while
somebody works on it. `deleted` says with `unresolved` how many requests without a known end there were. Of those, Lemma
keeps that they were sent and nothing that was said. What the host has changed in its documents stays, and so do its own
entries. The same command again is `unknown_conversation`.

### Who pays, and signing in

`accounts` says what there is to pay with for this profile, and never shows a key or a token:

```text
{"v":1,"event":"accounts","id":"b1","methods":["api_key"],"provider":"openai",
 "accounts":{"api_key":{"state":"ready","payer":"k…"},"chatgpt":{"state":"off"}}}
```

`set_key` with `key` and `workspace`? saves one like `lemma key set`, and `remove_key` removes it. `set_key` is the only
command with a secret in it, so a host does not write it into a log. What was asked before stays with whoever has
paid for it, see [above](#another-key).

**A ChatGPT plan can pay for a host only if all of this is so:** this Lemma was built with it, the host was started with
`--allow-chatgpt "NAME OF THE PROGRAM"`, somebody has signed in for this profile, and `auth` is `chatgpt`. Nothing that comes
through the protocol, from a model or from a project can switch it on. Without that start option, `chatgpt` is not among
the `methods`, and whoever asks for it gets `auth_not_allowed` before anything is sent. In a build without it, Lemma does
not start with that option.

- The name is that of the host's own product. Its users see it where they sign in. It is not Lemma's and nobody else's.
- **Whether OpenAI allows a program to offer that is between its maker and OpenAI.** Lemma cannot know it, and
  that it works is no permission. Read [OpenAI's terms](https://openai.com/policies/sign-in-with-chatgpt-terms/) first.
- `sign_in` opens the browser. Lemma talks to OpenAI itself and the host never sees an address, a code or a token. `cancel`
  ends it. `done` has the accounts, or a code such as `sign_in_declined`, `sign_in_timed_out`, `browser_unavailable` or `plan_off`.
  Whoever was signed in here before signs in again. With `"other":true` somebody else can, and that is another payer.
- `sign_out` ends the session. Here that is so in any case, and `confirmed` says whether OpenAI has said so as well.
- `disable_chatgpt` ends it for the rest of this process. Runs that a plan pays for get no further request, and nothing takes
  the place of the plan. To leave it off, the host starts Lemma without the option the next time. Somebody who was signed in
  stays so, and that cannot be used. Whoever wants that to end as well uses `sign_out` first. Conversations can still be read.
- A plan and a key are two payers. To change from one to the other takes a word about it like [another key](#another-key). A plan
  has no limit in dollars: `cost_of_plan`. A plan pays for nothing while nobody is there unless `allow_background` has said so.
- The sign-in of the command line is not that of a host, and neither can use the other's.
- OpenAI gives out a new session from time to time. If Lemma is to end just then, it waits for that first, for somewhat more
  than a minute at most. A host that ends the process by force at that moment can lose the sign-in, and nothing else.

### When something was interrupted

| What | After that |
| --- | --- |
| The reply to a command of a run was lost | Send it with the same `id`. It happens once |
| The reply to one of the commands of this chapter was lost | Look: `evidence`, `tools`, `accounts`, `list` say what is there. To do it again does no harm, except that `check` leaves a second record |
| A chore, and the session has ended | It has not happened or is complete. Begin it again |
| An `import` | It goes on at its `offset` |
| A program, and Lemma has ended | It was ended, and nothing of it is kept. The run is `paused`, and the model hears of it after `resume` |
| A yes, and Lemma has ended | It is worth nothing. The run is `paused`, and after `resume` somebody is asked again |
| A helper, and Lemma has ended | It is `paused` with its question. After `resume` it goes on if it is still allowed, else the model hears that it has ended |
| A request to a provider | It is `unresolved` and never sent again, see [above](#coming-back). That holds for helpers as well |
| A change in a project | `reconcile`, see [above](#an-answer-that-got-lost) |

## Usage

```text
{"v":1,"event":"usage","id":"u1","conversation":"c…","auth":"api_key","runs":2,"requests":3,"attempts":2,"checks":0,
 "active_ms":5120,"tokens":{"input":900,"cached":300,"cache_written":0,"output":120,"reasoning":40},
 "unknown":{"requests":1,"cached":1,"cache_written":2,"reasoning":1},"unresolved":1,
 "payers":[{"payer":"k…","runs":2,"requests":3,"unresolved":1}]}
```

This is one line in reality. `tokens` adds up what the provider has reported. `input` is everything the model has
read. `cached` is the part of it that came from a cache, `cache_written` the part that went into one, and `reasoning` is
part of `output`. `unknown.requests` counts the requests of which nobody knows any numbers. The other three count
those that reported their tokens without this part. A sum is a lower bound unless both numbers are 0.

`payers` says which key has paid for what of this, in the order in which they began. A request without a known end stays
with the key that it was sent with. A question that was stopped before it began has cost nobody anything, so it can be
missing there.

If anything has a price, there is also `"dollars":{"spent":"0.0312","reserved":"0.00"}`. `spent` is what the reported
tokens cost at list prices, and `reserved` the most that requests under a limit in dollars may have cost if nobody
knows. Requests without such a limit reserve nothing. If nobody knows what some of them have cost, for example because
they were served at another tier, `unpriced` says how many, and the other two numbers are without them. Each of `payers`
has its own `dollars`.

## Codes

| Code | Meaning |
| --- | --- |
| `hello_required`, `already_open` | The session begins with `hello`, once |
| `malformed`, `frame_too_large` | The line is no JSON object, or it is too long. There is no `id` then |
| `closing`, `internal` | The session is about to end, or something is wrong in Lemma. Begin a new session |
| `busy`, `conversation_busy`, `history_busy` | Something else is going on: here, in another process, or in the file. Try again |
| `run_open` | An earlier question of this conversation is not over. Nobody knows how long that takes, so `retryable` is false |
| `not_active` | Nobody works on the run right now. It is over, has not begun, or is paused, and then `resume` can say what `set_permission` would have |
| `not_paused` | Only a run that is paused can get more |
| `no_such_limit` | The run has no limit of this kind, so there is nothing to add to |
| `no_attempt` | There is no work without an answer |
| `conflict` | This `id` was used for something else, or this request has another answer already |
| `session_full` | Without saved conversations, a session has room for only so many runs. Begin a new one |
| `invalid_cursor`, `invalid_request` | The command makes no sense |
| `unsupported_version`, `unsupported_capability`, `unsupported_operation` | This version or this session does not have that |
| `capability_missing` | `ask` takes a host that offers `approvals`, and an open change one that offers what it was made with |
| `model_unsupported`, `effort_unsupported`, `model_changed` | See [above](#which-model-answers). Nothing was sent |
| `web_sealed` | This conversation or this question may contain what was not meant for a search, see [above](#looking-around-in-public) |
| `web_unsupported`, `web_not_cached` | The model or its provider has no such search, or an account does not allow it |
| `web_uncapped` | No limit in dollars is possible together with a search |
| `trust_required` | `auto`, `ask` and `approve` take a project that the user trusts, see [above](#where-and-what-is-allowed) |
| `project_required`, `project_changed`, `no_workspace` | `resume` has to name the project that the run began with, or none if it had none. For a question that was held, that is its own project, or that of the run before it if it has none. If the host has that no more, only `stop` ends it |
| `workspace_required` | The key of Anthropic needs to know where it pays, see [above](#the-key-of-a-host) |
| `approval_required` | The run waits for `approve` or `reject` |
| `approval_outdated` | That was about something else, or somebody has decided already |
| `action_unresolved` | Nobody knows whether a change has happened. A paused run asks again after `resume` |
| `host_unavailable` | A request could not go to the host just then. It has not left, and the run waits |
| `unknown_operation`, `invalid_result` | No request waits for this answer, or it does not fit |
| `run_finished` | The run is over, so `set_permission` has nothing to change |
| `unknown_run`, `unknown_conversation` | There is none with this name |
| `grants_required` | `resume` has to say again what programs and helpers may do, and where, see [above](#what-holds-for-a-question) |
| `input_changed` | A document is not as the user had it before them. Nothing was sent |
| `computation_unavailable`, `helper_modified`, `helper_missing`, `runtime_modified` and others | No program can run here, and nothing else runs them instead. `services` says why |
| `memory_unavailable` | This computer does not have as much memory as one program would get |
| `tools_unsupported` | This model cannot use tools, so neither programs nor helpers |
| `evidence_unavailable`, `unknown_item`, `item_removed`, `item_damaged`, `still_needed` | See [above](#files-and-checks) |
| `too_large` | `add_tool` would have to get more than `most_download` |
| `unknown_transfer`, `incomplete`, `hash_differs`, `file_unfit`, `disk_full`, `storage` | A file did not arrive. The last two are about the disk, and `file_unfit` is empty or larger than Lemma keeps |
| `unknown_checker`, `unknown_package`, `unknown_helper` | There is none with this name |
| `tools_busy`, `tools_locked` | Somebody is using that, or something else has the file open |
| `has_artifacts` | Programs have left files in this conversation, see [above](#deleting-a-conversation) |
| `cancelled` | Somebody has ended this before it was done |
| `signed_out`, `already_signed_in`, `plan_off`, `browser_unavailable`, `sign_in_declined`, `sign_in_timed_out`, `sign_in_failed` and others | See [above](#who-pays-and-signing-in) |
| `key_unusable` | That cannot be a key |
| `cost_of_plan` | Nobody knows what a question costs somebody with a plan, so there is no limit in dollars |
| `payer_changed` | Another key has paid for this so far, or the one that the user has agreed to is not there any more, see [above](#another-key) |
| `connection_changed` | The key was replaced while the run was active, or what is saved is no key |
| `storage_unavailable` | The protected storage of this computer cannot be read right now |
| `persist_unsupported` | This model cannot work with `persist` |
| `api_key_required`, `auth_not_allowed` | There is no key for this profile and provider, or the host may not use this way to pay |
| `history_newer`, `history_damaged`, `history_unavailable`, `history_full` | The file is from a newer version, damaged, out of reach, or the disk is full. Lemma leaves it as it is. The last two also come if it is from an earlier version and there is no room for a copy of it, see [below](#where-it-is) |
| `context_full` | What cannot be left out is too long for the model. The run is paused, and nothing is lost |
| `cost_unsupported`, `prices_outdated` | No limit in dollars is possible for this model or with this old version |
| `connection_silent` | Nothing at all came for ten minutes, or nothing could be sent for one or two, so Lemma gave up. A model that thinks does not count as silent as long as its provider sends something |
| `stream_ended` | The provider, or something on the way there, has properly ended a response that was not complete |
| `connection_lost` | The connection was cut. It can have been the provider, the network or this computer |
| `request_timeout` | The provider says that the request took too long |
| `unknown` | The provider has reported a failure without a code that Lemma knows. `detail` says in which form |
| `requests`, `time`, `cost` | This limit of the run is used up |
| `held` | The run is paused because the host has asked for that |
| `interrupted` | The process that worked on the run has ended. No request was on its way |
| `request_unresolved` | One was on its way, see [above](#coming-back) |
| `empty_response` | The model has sent no words. That can have cost something |
| `unreadable_response`, `response_too_large` | What the provider has sent is no answer that Lemma can read. That can have cost something |
| `refusal` | The model has declined to answer |
| `unreachable`, `untrusted` | There was no connection to the provider, or it was not the provider. Nothing was sent |
| `invalid_api_key`, `rate_limit_exceeded`, `insufficient_quota` and others | What the provider has said about a request, as `code` of `paused` or `finished`. There are many, and new ones come. A host shows a sentence of its own for those that it knows. Any other only means that the question got no further |
| `cost_unknown`, `cost_uncounted` | The run waits: this model, or an earlier request of the run, has no known price |

## Where it is

Conversations are in `host-NAME\conversations.db` below `%LOCALAPPDATA%\Lemma`, or below `LEMMA_HOME` if the host sets
that to the full path of another folder. The file and those that SQLite keeps next to it are not encrypted, and Lemma
does not check who may open the folder. They also contain every passage of a document that a model has read or changed.
It should belong to the user alone and be on a disk of this computer. Only one version of Lemma works with a profile at
a time: an update ends the old process before it starts the new one. If a new version changes the form of the file, it
keeps the file as it was next to it, as `conversations.v5.db` or `conversations.v5-2.db` with the number of the earlier
form. It does not report that, and the answer to `hello` can take some seconds then if the file is very large. Whoever
wants to delete conversations for good has to delete these copies as well. A host that deletes the file itself also
deletes what Lemma knows about earlier commands and requests without a known end. If it then sends one of those commands
again, that is a new request.

## What a host has to do

- Start Lemma by its full path, from where it was installed with the host. A bare `lemma` can be another program.
- Tie the life of the process to its own, for example with a job object. One process serves one profile and provider and
  works on one run at a time. It needs no console. It starts nothing itself, except for its own helper program if a
  question may run programs, and the browser for `sign_in`. These end with it. Do not keep it from starting children in a job
  object of their own.
- A window that closes is no reason to end anything. The program that has started Lemma has to stay for that. If it ends
  or the pipe breaks, the run is saved and waits for `resume`. To stop a run is always a command of its own.
- Know who sits in front of it, and show a conversation only to somebody who may see its profile and its project.
- Send `web` only with what may be seen by anybody. Text from a document, a note or an earlier private question is not,
  and neither is what a model has made of it, unless the user has read the words and agreed.
- Ask the user before a project is trusted, before a changed key pays for an earlier conversation, before programs or
  helpers are allowed, and before anything of `approval_required` happens. A host that cannot ask uses `read_only`. It shows what `operations` says, not what the
  model says about it.
- Answer every `request`. For a `request` whose `operation` has no entry yet, check right before anything happens
  whether it still holds: the project is open, trusted and named by this run, the permission allows it, and the revision
  is what it says. Answer `reconcile`, `withdraw` and every name that has an entry from that entry, whatever is allowed
  by now.
- [Keep its entries](#what-the-host-keeps-about-a-change) with its documents, and offer `edits` only if it can.
- Read all the time. Lemma holds back up to 256 KiB of events and then waits. A host that takes no reply for five
  seconds is taken for dead.
- Before an earlier version of the project comes back: `pause`, wait until the run is `paused` or `finished`, and look
  at the code. With `action_unresolved`, find out first what has become of that change.
- Close standard input when it is done, or send `shutdown`. Lemma then saves the run as described above and exits with
  the status 0. It is 1 if the host has gone away or something is wrong in Lemma.
- Accept lines somewhat longer than 1 MiB, because `accepted` repeats the prompt.
