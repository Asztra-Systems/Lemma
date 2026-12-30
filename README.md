# Lemma

A small, fast command-line agent for research conversations. Written in Rust.

You talk to a model from OpenAI or Anthropic in your terminal and pay with your ChatGPT plan or your own API key. With
Persist, Lemma keeps working on a question across several attempts instead of stopping at the first answer.

Conversations are saved on your computer. You can close the window at any time and go on later.

This is an early version. The model can search the web, if its provider offers that, and says where it has looked. If you
build Lemma [together with its Python](#with-python), the model can also run small programs, isolated from your files and
from the network, with public packages such as NumPy, SciPy and SymPy. It cannot read or change your files.

## Install

Lemma runs on Windows. Building it takes [Rust](https://rustup.rs) 1.96 or later and the Visual C++ build tools.

```powershell
cargo build --release --locked
target\release\lemma
```

For a program that also starts on computers without the Visual C++ runtime, set `$env:RUSTFLAGS = "-C
target-feature=+crt-static"` first.

### With Python

The Lemma above cannot run programs. The one that can is a folder with three parts that belong together: `lemma.exe`,
`exec\lemma-exec.exe`, which isolates programs with Microsoft's [MXC](https://github.com/microsoft/mxc), and `python`, a
CPython 3.14 that nobody else uses. Download `cpython-3.14.11+20261215-x86_64-pc-windows-msvc-install_only_stripped.tar.gz`
from [python-build-standalone](https://github.com/astral-sh/python-build-standalone/releases/tag/20261215) and run

```powershell
powershell -ExecutionPolicy Bypass -File exec\package.ps1 -Python PATH\TO\THAT\ARCHIVE -Out C:\SOME\NEW\FOLDER
C:\SOME\NEW\FOLDER\lemma
```

The script compares the archive with a known SHA-256. `lemma.exe` contains the SHA-256 of the other two parts and starts
nothing else, so pass the folder on as a whole and replace it as a whole. Without its other parts, `lemma.exe` works as
before and only runs no programs. Do not start the Python in there yourself: it would leave files behind, and Lemma does
not use a Python that has files which it does not know. Then make the folder again. It takes a Windows 11 that can
isolate programs as strictly as Lemma asks for. On any other, Lemma says so and never runs a program without that. It
also runs none while it has the rights of an administrator. It neither needs nor touches any other Python on your
computer.

## Use

`lemma` starts a conversation. The first time, it asks how it should get its answers and which model you want. Write at
the bottom. `/` shows the commands, and everything can be done from the keyboard.

You can go on writing while an answer is still coming:

| Key | Effect |
| --- | --- |
| Enter | Send. During an answer, your message waits above the line and goes out once that answer is complete |
| Ctrl+Enter | Add your message to the question that is being answered. `/now TEXT` does the same |
| Shift+Enter, Ctrl+J | Begin a new line |
| Up | Go to the messages that wait: Enter changes one, Ctrl+Enter sends it now, Delete removes it. Otherwise bring back what you wrote before |
| Ctrl+C | Stop the answer, or empty the line. Twice leaves |
| Esc | Go back, without any change |

What you add during an answer cannot change a request that has already left. The next request of the same question
contains it, and if the answer was already complete, Lemma sends one more. If it comes too late even for that, it goes
back to where you wrote it. What waits goes out only after an answer that has come to a good end.
Otherwise Lemma keeps it and asks you.

| Command | Effect |
| --- | --- |
| `/persist`, `/persist off` | Keep working on the next question until it is settled, or not |
| `/stop` or Ctrl+C | Stop the current answer |
| `/pause`, `/resume` | Wait after the current step, also if that is a program, and go on |
| `/resume 15m 10 $2` | Go on with more time, requests or dollars than before |
| `/attempt` | Show the last work that is there although there is no answer |
| `/now TEXT` | Add something to the question that is being answered or paused |
| `/queue TEXT` | Ask something next. While an answer is coming, a plain message does the same |
| `/web live`, `/web cached`, `/web off` | Choose [how far the model may look around](#the-web) |
| `/sources` | Show what was looked up for this conversation |
| `/permissions` | Choose [what the model may run by itself](#programs) |
| `/python` | Show the last program of the model and what it printed |
| `/research TEXT`, `/back` | Ask something in a new conversation that knows nothing of this one, and return |
| `/limits` | See or change what Persist may use for one question |
| `/status`, `/usage` | Show what is going on and what is left, or what this conversation has used |
| `/model`, `/effort` | Choose the model and how much it thinks |
| `/login` or `/account`, `/logout` | See or change who pays, sign out or delete the key |
| `/help`, `/quit` | List the commands, leave |

With Persist, a question gets up to 15 minutes and 24 requests, and with an API key up to $2.00. `/limits 30m 40 $5`
changes that for your next questions. Then Persist turns itself off, and what you ask next gets one answer again.

The model can keep notes while it works. If three replies in a row only keep notes or call tools without getting any
further, it has to go on without tools. If two such replies do not help either, the question ends there.

### The web

The model decides by itself whether a question needs a search. You see what it searches for and which pages it opens.
After an answer that cites something, up to eight sources stand below it with their whole addresses. `/sources` lists all
that was opened or cited in this conversation and some of what was only found. It asks nobody for that and also works when
you are signed out.

- `live` is what you get unless you choose something else. `cached` uses only pages that OpenAI has kept from before.
  Anthropic has no such choice, so Lemma does not search there with `cached`. `off` offers no search at all.
- **Whatever is in the conversation can get into a search**, in the model's own words, and so can what a program has
  printed. If something was said while the web was off, Lemma asks you before that conversation can be used for a search.
  For a question on the side, `/research` begins an empty one.
- `/web off` counts from the next request on, also in the middle of an answer. It cannot take back a search that has begun.
  It is remembered for new conversations. A version of Lemma from before there was a search forgets it if you change a
  setting there.
- The provider searches, not Lemma, and only within your request. A ChatGPT plan has no price for that. With a key, OpenAI
  and Anthropic charge $10 for 1,000 searches, and for what these bring as input. Nobody can say beforehand how many
  there will be, so there is no search in a question with a limit in dollars. Persist has such a limit with a key. What you
  say for such a question counts as said while the web was off. To search all the same, drop the limit with
  `/limits $off`, or with `--max-cost off` for one `lemma run`. The first one also holds for later questions, until
  `/limits default` or a new amount. The limits for time and requests stay.
- With OpenAI, what a page said can be gone for the model once its reply has ended. Without Persist, Lemma tells the model
  to answer in the same reply, and always to write down what it needs later, with the address, the version and the place.
  A later question can still make it open the page again. Notes of a model are its own words, and nothing here has checked
  them.
- With Persist, what a model of OpenAI writes in the reply that reports is usually only a remark, and Lemma never takes a
  remark for an answer. So Lemma asks it for two replies when it looks something up: one to read, write down and report, and
  one for the answer. If the limit leaves only one request, Lemma asks for the answer in that one. If the model has not
  reported by then that the question is settled, what it says is kept as an attempt, see `/attempt`.
- OpenAI puts a link where an answer cites what the same reply has looked up. For anything older it can send a mark that
  nobody else can read. Lemma leaves it out and says how many citations have no address.
- Nobody can see how much of a page or a PDF a model has read, so a long document may have been read only in part. Numbers
  of theorems and pages differ between versions of a paper. Look them up yourself before you rely on them.
- If a model or an account has no search, Lemma says so and sends nothing a second time. Ask again to go on without it.

A source below an answer is where the model says that something comes from. It does not show that the source says so, that
its theorem fits your case, or that anybody has checked it. A search result is not a page that was read, and an abstract
is not the paper. That a search finds nothing does not show that something is new or open.

### Programs

If your Lemma [came with its Python](#with-python), the model can write programs to compute examples, look for
counterexamples or test a formula, read what they print, and go on from there. `/permissions` says what it may do:

| Mode | What it means |
| --- | --- |
| `auto` | The model runs programs when they help. This is what counts until you choose something else. Lemma still asks before it looks for a [package](#packages) that few people use |
| `ask` | You see each program before it runs. A yes is for this one program and this one time. Enter alone is a no |
| `read-only` | The model runs nothing |

The choice counts at once, also during an answer, and in every window that you open later. A window that is already open
keeps its own. `ask` and `read-only` also stop a program that is running. A model cannot change the choice, and Persist
does not widen it. A script runs programs only with `lemma run --compute`, whatever you have chosen here.

A program sees Python's standard library, the [packages](#packages) that it has asked for, itself, a folder of its own
and what Windows shows to every isolated program. It does not see your files, the folder in which you have started
Lemma, your conversations or the keys and accounts that you have given to Lemma. It has no network, no windows and no
input.

What Windows shows to every isolated program is more than you may expect: the names of the computer and of your user
account, addresses of its network adapters, the fonts that are installed, whether a folder exists, and much of the
registry. That includes the **environment variables that are saved for your account** in the settings of Windows or with
`setx`. Lemma passes none of them on, but a program can look them up there, and what it prints goes to the provider. So
do not keep a key in a saved variable on a computer where models may run programs, or use `ask` or `read-only`.

Its folder is kept while the model works on the same question and is deleted after that. If you leave with `/quit` in
between, it is deleted as well, and Lemma tells the model. If the window was closed or Lemma has crashed, it stays until
that question goes on and ends, or until a program runs for another one.

| | |
| --- | --- |
| Kept by Windows | 1 GiB of memory for the program and everything that it starts, 4 processes at once |
| Set by Lemma, and a program can ask for something else | 2 threads for numerical libraries, because each of theirs takes memory |
| Watched by Lemma, which ends the program shortly after | the time that the model has asked for, at most 5 minutes and never more than the question has left, twice that in processor time, 256 MiB or 2,000 files in its folder, 4 MiB of printed text. It also ends one that writes more than about 2 GiB in all, or that leaves less than 1 GiB free on the disk |
| Not limited | how fast it reads and writes, how much of the processor it uses in its time, and memory that it only shares |

The model reads at most 24 KiB of what a program prints and as much of its error messages, and is told if something was
left out. Whatever a program finds is evidence for the cases that it has tried. It is no proof, and Lemma does not call an
answer supported because of it. `ssl`, `tkinter` and `winsound` do not work in there, and neither do `pbkdf2_hmac` and
`scrypt` of `hashlib`, because they need the part of Windows that shows windows. `ctypes` works, except with libraries that
need that part too.

If Lemma or the computer stops while a program is running, its result is lost. Lemma says that and never runs it again
by itself. Looking at an old conversation runs nothing.

#### Packages

A program can name public Python packages that it needs, such as `numpy` or `scipy==1.18.1`. The first time, Lemma gets them
from [PyPI](https://pypi.org), with everything that they need themselves, and says what it is downloading. After that they
are on your computer, also for other conversations and without a network. Nothing is installed anywhere else.

- In `auto`, and with `lemma run --compute`, this happens by itself for the 15,000 packages that are downloaded most,
  and for those that you have allowed before. In `ask`, you see the names before anything is looked up. In `read-only`,
  nothing is looked up or downloaded.
- PyPI learns the names of the packages, your address on the internet, that Lemma asks for them, the kind of your
  processor, and the versions of Windows, Python, `pip` and OpenSSL. Nothing else of your conversation gets there. But a
  name is a word of the model, and it could have something private in it. So Lemma asks you before it looks for any name
  that is not on its list, also in `auto` and also if the name stands in your question. `lemma run` cannot ask, so there
  such a program does not run. `lemma packages add` allows a name.
- Only Lemma has a network for this, never a program. It takes names and versions, no addresses, folders or options, and
  only packages that PyPI has ready-built for this Python. What would have to be built here first is turned down, because
  building runs code of the package. Your own settings for `pip`, other indexes and proxies do not count.
- Each file has to be at files.pythonhosted.org and have the SHA-256 that PyPI names for it. It is unpacked in the same
  isolation in which programs run, so nothing of a package ever runs outside of that. A program can read the packages
  that it has named and what these need, and cannot change them. The first time that a Lemma uses a package, it looks at
  every file of it, and gets the package again if one was changed.
- Whoever has published a package decides what is in it. Lemma does not judge that. What it does when a program uses it
  stays within the limits above.
- Once Lemma has versions for some names, the same names go on to mean these. A program that names other packages as well
  can get newer ones. The model reads which versions a program had. Remove a package to get a newer one, or let the program
  name a version.
- One download has at most 300 MiB. More than 5 GiB is not kept: what nobody has used for the longest time goes first.

`lemma packages` shows what is here and how much room it takes. `lemma packages add numpy scipy` gets something before it is
needed, for example for a journey. `lemma packages remove numpy` deletes it and what was chosen together with it, and
`lemma packages remove --all` deletes everything.

NumPy, SciPy, SymPy, mpmath and Matplotlib are part of Lemma's tests. Others that only compute have worked when they
were tried once, such as pandas, scikit-learn, NetworkX and Z3. Matplotlib and Pillow draw to files: PNG, JPEG, SVG and
PDF. They can also show windows, but not in there: whatever has to do with a screen or the clipboard fails, because
Lemma has libraries for them in which every such function does (`exec/windowless.rs`). For now a figure goes with the
folder of its question, so it is of use to a program that reads it again and to nobody else. Other packages that need
the part of Windows that shows windows do not work, among them PyTorch and JAX. The model is told so when it tries.

### Native Persist

OpenAI has an experimental mode of its own for GPT-6.3 Astra, in which the model works on one question for up to 24
hours and chooses its effort itself. Lemma has the code for it, as `/persist native` and `lemma run --native-persist`,
but **this version turns it down and sends nothing**. OpenAI does not say how often the model reads everything again
within one request, so nobody can promise what a request costs at most, and closing the connection does not make sure
that the work has ended. The code has only been tested against a server on the same computer that imitates OpenAI, never
against OpenAI itself.

It would need an OpenAI API key and a limit in dollars. It is no part of a ChatGPT plan, of Anthropic's models or of
`lemma serve`. Lemma never puts anything else in its place, and its own limits would hold as well. When OpenAI's 24
hours for a question are over, only `/resume` would begin new ones for it.

### Long conversations

A long conversation does not end when the model can read no more of it. Lemma then goes on with a record of it: your
question word for word, what checks have found, what you have added and nobody has dealt with, the model's own notes and
the latest exchanges. The model can look up everything else. The conversation on your computer stays complete, and
putting the record together costs no request.

## When an answer does not come

A connection can break, a provider can fail, and a limit can end a question in the middle of the work. What the model
had finished by then is saved, and `/attempt` shows it. It is not an answer, and nothing has checked it. Showing it asks
nobody and costs nothing.

`/resume` goes on from there. That is a new request, and the one that got lost still counts toward your limits, because
you may have to pay for it. After a limit, say how much more the question may use, for example `/resume 10` for ten more
requests. Nothing goes on by itself. If you ask something else, the question before it ends there, and its work stays in
the conversation.

You can still change a question that waits. If you have paused it, or if Lemma was closed in the middle of it, whatever
you write is added to it, and only `/resume` sends anything. If a limit or a failure has ended the work, Enter asks
something new instead, and Ctrl+Enter or `/now` adds to the question.

You cannot go on after `/stop`, after the model has declined, or with another account or key. The same holds if the
provider has turned a request down because of its policies, because the request was invalid, or for a reason that Lemma
does not know. Sending it again, or in another form, would only be a way around that. What was finished before stays,
and you can ask something else. The conversation still contains the question, so ask in a new one if it was about a
policy, or if the next question fails in the same way. There is one exception: if the provider can no longer read the
history, `/resume` goes on with a record of the conversation instead.

## Go on later

```powershell
lemma history          # the latest conversations
lemma history ID       # print one of them
lemma resume ID        # open it again
lemma delete ID
```

To see what each question has used, begin with `lemma --report run.jsonl` or `lemma resume ID --report run.jsonl`. Lemma
then adds a line to that new file whenever it has worked on a question, with [the same fields](docs/report.md) as for a
script.

Opening a conversation sends nothing. If a window was closed or the computer crashed between two requests, the question
waits for `/resume`. If that happened while a request was on its way, nobody knows what became of it. Lemma does not
repeat it, because you could pay for it twice, and that question is over, because the model may have declined it. What
was finished before is saved. `/attempt` shows it, and your next question can build on it.

A conversation stays with the account or key that it began with, and with its model. Other accounts and keys cannot open
it, and no other provider ever sees it. To use another one, start a new conversation.

## Scripts

`lemma run` answers one prompt without saving it. Only the answer, or what there is of it, goes to standard output.

```powershell
lemma run "Is every group of order 15 cyclic?"
lemma run --persist --time 15m --max-requests 10 "Find a counterexample."
lemma run --auth api-key --max-cost 0.50 "Is every group of order 15 cyclic?"
Get-Content -Raw -Encoding UTF8 question.txt | lemma run -
```

PowerShell can change characters such as ℚ on their way through a pipe or into a file. This line keeps them as they are
until you close the window:

```powershell
$OutputEncoding = [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
```

`lemma run` uses the account or key and the model that `lemma` starts with. To use something else that you have already
set up, name it:

```powershell
lemma run --provider anthropic "Is every group of order 15 cyclic?"
lemma run --auth api-key "Is every group of order 15 cyclic?"
```

A script searches the web only if you say so, with `--web live` or `--web cached`. What was looked up goes to standard
error, and so does each source, as `lemma: source: ADDRESS "TITLE"`:

```powershell
lemma run --web live "Who proved that every odd number above 5 is a sum of three primes, and where?"
```

It runs [programs](#programs) only with `--compute`. Nobody is there to ask, so that allows all that the model writes
for this one question, and the packages that it needs for that. If parts that it needs are missing, Lemma says so and
asks nothing. If they turn out to be changed, the model is told that nothing can run:

```powershell
lemma run --compute "How many domino tilings does a 4 by 8 board have?"
```

`--auth api-key` means your OpenAI key unless you also name Anthropic. If what you say fits both your plan and your key,
and neither was your last choice, Lemma sends nothing and asks you to say which one.

`--persist` has the same limits unless you set others. `lemma run` exits with 0 if its outcome is `answered`,
`supported` or `unverified`, as explained below, and with 130 if you stopped it. It exits with 2 if a run cannot begin,
for example because an option is wrong or a file is in the way. Any other end is a 1, also if nothing would take the
answer, its report or the file for an attempt. `lemma --help` lists all options.

A script can keep work that has not become an answer:

```powershell
lemma run --persist --attempt attempt.txt "Find a counterexample."
```

The file gets the last finished attempt as soon as there is one, or unfinished work until then. It stays there if a
later request fails or the program is killed. It is empty once an answer has been printed. Lemma never begins with a
file that was there before.

Other programs that read the file find a whole attempt, or for a moment between two attempts no file at all. Until the
run has ended, Windows keeps them from changing it. If one of them has the file to itself, Lemma waits for up to five
seconds. If somebody manages to put another file in its place, Lemma does not write over that one. If the new attempt
cannot get there, it stays in a file next to it such as `lemma-1a2b.tmp`, if there is room on the disk. Lemma tries again
with the next attempt, and if that does not help either, it names the file at the end and exits with 1.

If Lemma is killed while it writes, such a file and one such as `lemma-1a2b.old`, with the attempt before, can stay
behind. Both are whole, unless the `.tmp` was still being written. Look at `attempt.txt` before you delete them.

Without `--attempt`, nothing of a script's work is kept. `lemma run` cannot go on with it later.

To repeat an experiment, put everything that matters into the command. It holds for this run and changes no setting:

```powershell
$OutputEncoding = [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Get-Content -Raw -Encoding UTF8 question.txt | lemma run --auth chatgpt --model gpt-6.3-astra --effort max `
  --persist --max-requests 24 --time 60m --usage --report run-1.json - > answer-1.txt
```

If this model is not known to offer the effort that you name, or your account cannot use the model, there is no answer
instead of one from something else. `--usage` says on standard error what the run has used. `--report` writes that and
more to a new JSON file, with an entry for each request. Every run that begins leaves one, also if it fails, so each
needs a name of its own. It contains no question, no answer and no account. [Its fields](docs/report.md) tell apart what
was zero and what the provider has not said.

Every run ends with one of these. An answer that has arrived is not an answer that is right:

| Outcome | Meaning |
| --- | --- |
| `answered` | The model has finished its answer. Nothing here has checked it |
| `supported` | The answer cites a check that has accepted the evidence. `lemma run` has no such checks yet |
| `unverified` | A whole answer that only the model vouches for, or one that a check has rejected |
| `partial` | The model says that a part is settled and the rest is open |
| `blocked` | The model says that it cannot go on, or its last replies got no further |
| `limit` | The time, the requests or the money ran out. What there is may be incomplete |
| `interrupted` | The reply broke off, or nobody could read it. It may still count toward your usage |
| `stopped` | You stopped it, or nothing would take the answer |
| `refused` | The model declined |
| `incomplete` | The reply had no words, or it ended early, for example at the longest one that the model may write |
| `paused`, `failed` | Something else is in the way, such as a limit of your plan, a missing connection or a request that the provider turned away. The message says what |

Set `LEMMA_THEME` to `dark` or `light` if the colors do not suit your terminal. With `NO_COLOR` there are none. With
`LEMMA_THEME=lines` the conversation goes on line by line instead of having a place to write at the bottom, which suits
screen readers, and `plain` is the same without colors. There `/now` does what Ctrl+Enter does otherwise.

## Who pays

- **ChatGPT plan.** Questions that you ask in Lemma use what your plan includes, or your credits balance if your
  ChatGPT settings allow that. See and manage it at <https://chatgpt.com/settings/usage>.
- **OpenAI API key.** OpenAI bills the owner of the key.
- **Anthropic API key.** Anthropic bills the owner of the key. A Claude plan does not cover it. If the key belongs to a
  whole organization, Lemma asks once which workspace pays.

Models differ in what they offer. `/effort` lists what the chosen one accepts, and Persist needs a model that can use
tools.

Lemma itself is free. It always shows who pays below the place where you write, and never changes that on its own, also
not when a limit is reached or another window saves another key. Nothing is sent twice. You can limit a run by time and
by number of requests, and with an API key in dollars. Before each request Lemma works out the most that it could cost,
and sends it only if that still fits. A limit that you set during a request holds from the next one on. This uses the
list prices of 2026-12-26 without taxes or discounts. It leaves room for the 10% that Anthropic adds if a workspace
keeps its data in the United States. For a model whose price it does not know, and once these prices are half a year
old, Lemma refuses a limit in dollars. A plan has no price for each request, so it has no such limit either.

"Supported" means that a check has accepted the evidence. A proof that only the model vouches for stays "Not verified",
however sure the model is.

## Privacy

- Your messages, and what Lemma adds to them, go to the provider that you chose. Lemma sends them nowhere else. When a
  model [searches the web](#the-web), its provider can pass words from the conversation on to a search service and to the
  pages that it opens. `/web off` prevents that. Lemma has no telemetry and no update check. It asks OpenAI not to keep
  answers for later retrieval. What else a provider keeps is a matter of its own terms, for
  [OpenAI](https://openai.com/policies/) and for [Anthropic](https://www.anthropic.com/legal).
- To use a ChatGPT plan, you sign in on OpenAI's page in your browser. Lemma receives your email address, an account
  number and tokens that it may use on your behalf. It never sees your password. OpenAI receives the name Lemma CLI and
  a random number that stands for this computer.
- [Programs](#programs) of the model run on your computer. What they print goes to the provider, like everything else that
  the model reads. A program can see in which folder it runs, and usually your Windows user name is a part of that. The
  files of a program are in `compute` in Lemma's folder as long as a question goes on. The code and what the model has
  read of the output stay in the conversation.
- When a program needs a [package](#packages) that is not on your computer, Lemma asks pypi.org for it and downloads it from
  files.pythonhosted.org. Packages are in `packages` in Lemma's folder.
- Accounts and keys stay in `%LOCALAPPDATA%\Lemma`, encrypted by Windows so that only your user account can read them.
- Conversations are in the same folder, in `cli\conversations.db`. They contain your messages, the answers and what the
  model needs to go on, such as its encrypted reasoning. They contain no key, token or email address, unless you type
  one. The file is not encrypted. It and the files that SQLite keeps next to it can be opened by whoever may open the
  folder. Usually that is you and the administrators of the computer, unless another program has let somebody else into
  your Windows profile.
- Set `LEMMA_HOME` to the full path of another folder to keep all of this there. Lemma does not check or change who may
  open that folder, so choose one that is yours alone, on a disk of this computer. Keys stay encrypted anywhere.
  Conversations do not, and on a network drive two computers could damage them.
- A new version of Lemma can change the form of that file, and then an earlier version cannot read it any more. Before that,
  Lemma keeps the file as it was, for example as `conversations.v5.db` in the same folder, and says so. If it cannot, it
  changes nothing. Close every other Lemma before you use a new version for the first time. With a very large file they
  could be kept waiting for too long.
- To go back, close every Lemma. Move `conversations.db`, any `conversations.db-wal` and `conversations.db-shm`, and the
  folder `open` next to them somewhere else. Then copy the kept file to `conversations.db` and use the earlier version.
  What was said since the update is only in the file that you have moved. A question that was open then is open again, even
  if it has been answered since, and going on with it asks the model once more. Delete the kept file once you do not need
  it.
- `lemma delete` removes a conversation from that file and leaves accounts and keys alone. It is no secure erasure:
  traces can remain on the disk or in backups. If there is a file from before an update, the conversation can still be in
  there, and Lemma says where that file is. If a conversation has open work, a request without a known end or an account
  that is not connected, it asks for `--anyway`. What stays on record of a request without a known end is its
  time and random names for the question and for whoever paid, but nothing that was said.
- `/logout` ends the session at OpenAI and removes it here, or deletes the saved key. You can also disconnect Lemma in
  ChatGPT's settings. To remove everything, log out and delete that folder.

## Other programs

`lemma serve --stdio --profile NAME` lets another program talk to Lemma in lines of JSON. Such a program needs an API
key of its own, from OpenAI or, with `--provider anthropic`, from Anthropic. It cannot use a ChatGPT plan or the key
that you saved for yourself, and it cannot see your conversations. `lemma key set --profile NAME --provider openai`
saves one, and `status` and `remove` in the place of `set` look for it and delete it. [The protocol](docs/protocol.md)
can start, stop and follow runs, save conversations for hosts that ask for that, let a model read and change what is
open in a host that offers it, and let it search for questions that contain nothing private. A model that answers a host
cannot run programs through Lemma. It may still change.

## Development

```powershell
cargo test --locked
cargo test --locked --no-default-features
cargo run --features demo -- --demo
```

The tests contact nobody. The demo is a scripted model for trying Lemma without an account. A build without default
features leaves out ChatGPT plans and works with API keys only.

What isolates programs is a package of its own in `exec`, so that `lemma.exe` contains nothing of it. Tests that really run
programs need a folder that `exec\package.ps1` has made:

```powershell
cargo test --locked -p lemma-exec
$env:LEMMA_PACK = "C:\SOME\NEW\FOLDER"; cargo test --locked --test connections
```

If `LEMMA_PYPI` names another folder, for packages, the same command also runs the tests with NumPy, SciPy, SymPy, mpmath
and Matplotlib. They are the only ones that need the internet: the first time they download about 80 MB from PyPI.

## License

[Apache-2.0](LICENSE). The components in the Windows executable are listed in
[THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt), those of `lemma-exec.exe` in
[exec/THIRD-PARTY-NOTICES.txt](exec/THIRD-PARTY-NOTICES.txt) and those of its Python in
[exec/PYTHON-NOTICES.txt](exec/PYTHON-NOTICES.txt).
