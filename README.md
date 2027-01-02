# Lemma

A small, fast command-line agent for research conversations. Written in Rust.

You talk to a model from OpenAI or Anthropic in your terminal and pay with your ChatGPT plan or your own API key. With
Persist, Lemma keeps working on a question across several attempts instead of stopping at the first answer.

Conversations are saved on your computer. You can close the window at any time and go on later.

This is an early version. The model can search the web, if its provider offers that, and says where it has looked. In a
folder that you allow, it can read and change [your files](#your-files). It can also run programs in Python, C++ and C,
isolated from everything else of yours and from the network, with public packages such as NumPy, SciPy and SymPy and with
public libraries such as GMP, FLINT and Eigen.

## Install

Lemma runs on Windows 10 and 11 with 64 bits. It needs no Python, no compiler and nothing else. Running programs takes a
Windows 11 that can isolate them strictly enough. On any other, Lemma says so and does everything else.

Nobody has published a download yet. Until then, [build the installer](packaging/windows/README.md) or [Lemma
alone](#build-it-yourself).

1. Start `Lemma-0.1.0-windows-x64-setup.exe` and choose Install. It is for you alone and asks for no administrator.
2. Open a new terminal. One that was open before does not know the word `lemma` yet, and neither does one in an editor
   that was open before.
3. Go to a folder in which you want to work, and type `lemma`. It asks you to sign in, and then you can begin.

```powershell
cd C:\Users\you\Research
lemma
```

This version is not signed, so Windows can warn you before it starts. If Smart App Control is on, Windows can refuse Lemma,
or the programs that it compiles for the model, which nobody signs. Lemma does not work around that.

| | |
| --- | --- |
| Where it is | `%LOCALAPPDATA%\Programs\Lemma`, with `bin` at the end of your PATH. It changes nothing else there, and nothing for other users |
| A newer version | Close Lemma and start the newer installer. It replaces the program as a whole, or not at all. If Lemma is running, it says so and changes nothing |
| Remove it | In the settings of Windows, under Installed apps. Your conversations, keys, packages and kept results stay in `%LOCALAPPDATA%\Lemma`. Sign out with `/logout` first if your account should not stay, and delete that folder yourself if nothing should |
| Without a window | `Lemma-0.1.0-windows-x64-setup.exe /S`, and also `/NOPATH`, `/STARTMENU` and, as the last word, `/D=C:\SOME\FOLDER`. `"%LOCALAPPDATA%\Programs\Lemma\uninstall.exe" /S` removes it. The exit code is 0 if it worked and 3 if Lemma is running |
| Without an installer | Unpack `Lemma-0.1.0-windows-x64.zip` into a folder that belongs to you and start `bin\lemma.exe`. It uses the same conversations. Keep what is in `bin` together |

`LEMMA_HOME` names another folder for what Lemma keeps.

### Build it yourself

Building Lemma takes [Rust](https://rustup.rs) 1.96 or later and the Visual C++ build tools.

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

Let the folder belong to you, and do not unpack it as an administrator, except below `C:\Program Files`. Lemma writes into
the rights of its own folders which programs may open them. Where Windows does not let you change those, no program runs,
and Lemma says so.

A fourth part is optional: `sat`, with a solver for [formulas](#formulas) and a checker for its proofs. `exec\sat.ps1`
builds it from the sources of CaDiCaL 3.0.1 and cake_lpr with a compiler that it unpacks into a temporary folder. The
script says where these three files come from and compares each with a known SHA-256, and what it has built as well.
Then add `-Sat` with that folder to the command above. It makes the folder of Lemma 2.3 MB larger.

```powershell
powershell -ExecutionPolicy Bypass -File exec\sat.ps1 -Compiler FILE -Solver FILE -Checker FILE -Out C:\ANOTHER\NEW\FOLDER
```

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
| `/workspace` | See or change what the model may do with [your files](#your-files) |
| `/changes`, `/undo` | Show what Lemma has changed in your files, and take it back |
| `/permissions` | Choose [what the model may do by itself](#programs), with programs and with your files |
| `/compute` | Choose [how long one program may run](#how-much-a-program-can-have) and how much memory it may have |
| `/python` | Show the last program of the model and what it printed |
| `/lean`, `/lean on`, `/lean off` | See what there is of [Lean](#proofs-in-lean), and choose whether the model can have proofs checked with it |
| `/research TEXT`, `/back` | Ask something in a new conversation that knows nothing of this one, and return |
| `/delegation off`, `ask`, `auto` | Choose whether the model may have [a helper](#helpers) |
| `/agents` | Show who helps now or has helped, and what came of it. `/agents stop` stops whoever works |
| `/verify` | Have a helper look for errors in the last answer, this once |
| `/limits` | See or change what Persist, or a question with helpers, may use |
| `/status`, `/usage` | Show what is going on and what is left, or what this conversation has used |
| `/model`, `/effort` | Choose the model and how much it thinks |
| `/login` or `/account`, `/logout` | See or change who pays, sign out or delete the key |
| `/help`, `/quit` | List the commands, leave |

With Persist, a question gets up to 15 minutes and 24 requests, and with an API key up to $2.00. `/limits 30m 40 $5`
changes that for your next questions. With the last of these requests, the model is told to answer with what it has by
then, and `/resume 10` lets it go on all the same. Persist turns itself off after the question, and what you ask next
gets one answer again.

The model can keep notes while it works. If three replies in a row only keep notes or call tools without getting any
further, it has to go on without tools. If two such replies do not help either, the question ends there.

### Your files

Go to a folder and start Lemma there. It can be empty or hold a project that you have had for years. Nothing has to be
set up in it, and Git is not needed:

```powershell
cd C:\Users\you\Research\sum-free-sets
lemma
```

`lemma --cd PATH` does the same from anywhere else. Where `lemma.exe` itself lies makes no difference. Lemma shows the
folder at the top, and the first time it asks what the model may do there:

| Choice | What it means |
| --- | --- |
| Yes, and remember that | The model reads, writes and changes files in this folder, and runs programs from it, as `/permissions` allows. The next time, nobody asks |
| Yes, this time only | The same until you leave |
| Only read, and remember that | It reads, and changes and runs nothing from here |
| No | The conversation goes on without files |

It only counts for this folder and what is in it, and never for one above it. Until you have said yes, no file in it is
read. If the web is on and something is in the folder, Lemma asks one thing more: whether a search may contain what the
model has read there. Without your yes, the conversation searches the web no more once the model has read a file of
yours.

Then say what you want. This is one request, and it can leave `research.md`, a program, a table and a figure in the
folder, under the names that you or the model choose:

> Investigate this problem. Write a C++ program that looks for counterexamples, run it, save the results as a CSV, draw
> a figure, and write a summary in research.md.

| | `auto` | `ask` | `read-only` |
| --- | --- | --- | --- |
| Look for files, search and read them | yes | yes | yes |
| Write, change, move and rename them | yes | asks each time | no |
| Run a program from the folder | yes | asks each time | no |
| Delete a file, or change `LEMMA.md` | asks each time | asks each time | no |

| Command | Effect |
| --- | --- |
| `/workspace` | Show the folder, what the model may do in it, and what is remembered |
| `/workspace on`, `off`, `forget` | Ask you again, go on without files, or forget what you have said about this folder |
| `/workspace web on`, `web off` | Choose whether searches can contain what was read here |
| `/changes`, `/changes FILE` | List what Lemma has changed in this conversation, or show what is different in one file since Lemma first changed it |
| `/undo`, `/undo FILE` | Take back what the last question has changed, or all changes of one file |

- **Nothing is overwritten that the model has not seen.** To change a file it has to have read it as it is now. If you
  or another program have changed it since, nothing happens, and the model reads it again. `/undo` also leaves alone
  what somebody else has changed since. A file is complete before it takes the place of the old one. Its line ends and
  its encoding stay as they were: UTF-8, UTF-16, or the old Western one of Windows.
- `/undo` needs no Git. Lemma keeps what was there before among its own data, up to 512 MiB for one file, until you
  delete the conversation. It is meant for what Lemma has just done and is no backup.
- The model reads and writes text: Markdown, LaTeX, Typst, Python, C++, Lean, BibTeX, CSV, JSON and whatever else is
  text. Of an image, a PDF or an archive it learns only what it is. But its programs can read any file, and write one.
- A program of the folder runs in the [sandbox](#programs) like every other one. It gets **copies** of the files that
  the model names, at most 300 with 1 GiB, and never sees the folder itself. What it may leave is named before it runs.
  Lemma keeps an exact copy of each such result with its [hash and where it comes from](#kept-files-and-checks), and
  puts it into the folder. It takes the place of an earlier result, but not of a file that somebody has changed and that
  the model has not read. A check counts for that copy, and not for the file if you change it later. `lemma artifacts
  ID` says which is which.
- If you write a `LEMMA.md` into the folder, the model follows it there as it does what you say, for example how you
  want your notation or your proofs. It cannot allow anything that you have not allowed. Lemma never makes one by
  itself.
- In a whole disk or your whole user folder, the model gets no files, and neither in the folders of Windows, of programs
  or of Lemma itself. For your whole Desktop, Documents or Downloads, Lemma advises against it, and Enter alone is a no.
  A folder in there is fine.
- No link, junction or `..` leads out of the folder. Names that usually mean passwords or keys, such as `.env`, `.ssh`,
  `*.pem` and `credentials.json`, are neither read nor written, and neither is `.git`. Lemma can tell them only by their
  names, so do not keep a password in `notes.txt` in a folder where a model works.
- Lemma looks at the folder only when the model asks for something, so a large one does not make it slower. It writes
  nothing of its own there, and a conversation that needs no file leaves none.
- `lemma resume` goes back to a conversation with its folder, wherever you start it. If the folder is gone, the
  conversation goes on without files and says so. Start with `--cd` and the new path if it has moved.
- `/research`, [helpers](#helpers), [Native Persist](#native-persist) and `lemma run` get no files of a folder. They
  know what the conversation tells them.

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
counterexamples or test a formula, read what they print, and go on from there. It writes Python, or [C++ and
C](#c-and-c) where speed decides. `/permissions` says what it may do:

| Mode | What it means |
| --- | --- |
| `auto` | The model runs programs when they help. This is what counts until you choose something else. Lemma still asks before it looks for a [package](#packages) that few people use, and before it gets [source code](#libraries-for-c-and-c) from GitHub |
| `ask` | You see each program before it runs. A yes is for this one program and this one time. Enter alone is a no. Lemma's own [checkers](#kept-files-and-checks) and its [solver](#formulas) run without a question |
| `read-only` | The model runs nothing, and no checker or solver either |

The choice counts at once, also during an answer, and in every window that you open later. A window that is already open
keeps its own. `ask` and `read-only` also stop a program that is running. A model cannot change the choice, and Persist
does not widen it. A script runs programs only with `lemma run --compute`, whatever you have chosen here.

While programs are allowed, each request also tells the model how to use them. That is about 6 KB more that the model
reads each time, or 8 KB with `/lean on`. With `read-only` it is left out.

A program sees Python's standard library, the [packages](#packages) that it has asked for, itself, a folder of its own
and what Windows shows to every isolated program. It does not see your files, except for copies
of those that [the model names](#your-files), your conversations or the keys and accounts that you have given to Lemma. It
has no network, no windows and no input.

Your own part of the Windows registry is closed as well, with the environment variables that are saved for your account in
the settings of Windows or with `setx`. The sandbox of Windows alone would show most of it. So Lemma also takes your own
rights away from every program, tests that before each start, and starts nothing where it does not hold.

What Windows shows to every isolated program is still more than you may expect: the names of the computer and of your
user account, addresses of its network adapters, the fonts that are installed, whether a folder exists, and what the
registry has for all users of this computer. That includes the **environment variables that are saved for the whole
system**. Lemma passes none of them on, but a program can look them up there, and what it prints goes to the provider. So
do not keep a key in a variable of the system on a computer where models may run programs, or use `ask` or `read-only`.

The folder of a Python program is kept while the model works on the same question and is deleted after that, but for
[what the model wants to keep](#kept-files-and-checks). If you leave with `/quit` in between, it is deleted as well, and
Lemma tells the model. If the window was closed or Lemma has crashed, it stays until that question goes on and ends, or
until a program runs for another one.

#### How much a program can have

`/compute` shows and changes the most that one program can have, in Python and in C++. You never have to set it.

| | Usually | Possible |
| --- | --- | --- |
| Time | 5 minutes | 15 or 30 minutes, 1 hour, or any time from 1 minute to 24 hours |
| Memory | automatic: 1 GiB in Python, up to 4 GiB in C++ if the program asks for it | 1, 2, 4 or 8 GiB, if the computer has more than that |

`/compute 2h 8gb` does it in one line, `/compute auto` leaves the memory to Lemma again, and `/compute default` brings
everything back. You can also type this while the model works. Then it counts from the next program on, and what is
running keeps what it has. Lemma remembers it, also for `lemma run --compute`.

- This is a limit and nothing that is set aside. The model is told what it may ask for, and most programs need far less.
- It has nothing to do with Persist. But if a question has a time limit, no program goes on after that, so a long one
  needs `/limits 3h` as well if Persist or helpers are on.
- `/stop`, and `/permissions read-only`, end a program at any time. One program runs at a time.
- What a program has worked out and not printed is lost when it is ended or the computer restarts. Nothing continues it.
- Lemma does not keep Windows awake. The time goes on while the computer sleeps, so set it to stay on for a long program.
- The compiler, the [solver](#formulas), [Lean](#proofs-in-lean) and Lemma's own checkers have limits of their own, and
  this changes none of them.

These are all limits of a program:

| | |
| --- | --- |
| Kept by Windows | the memory for the program and everything that it starts, 4 processes at once |
| Set by Lemma, and a program can ask for something else | 2 threads for numerical libraries, because each of theirs takes memory |
| Watched by Lemma, which ends the program shortly after | the time that the model has asked for, at most that of `/compute` and never more than the question has left, twice that in processor time, 256 MiB or 2,000 files in its folder, 4 MiB of printed text. It also ends one that writes more than about 2 GiB in all, or that leaves less than 1 GiB free on the disk |
| Not limited | how fast it reads and writes, how much of the processor it uses in its time, and memory that it only shares |

The model reads at most 24 KiB of what a program prints and as much of its error messages, and is told if something was
left out. Whatever a program finds is evidence for the cases that it has tried. It is no proof, and it never counts as a
[check](#kept-files-and-checks) of an answer. `ssl`, `tkinter` and `winsound` do not work in there, and neither do
`pbkdf2_hmac` and `scrypt` of `hashlib`, because they need the part of Windows that shows windows. `ctypes` works,
except with libraries that need that part too.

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
Lemma has libraries for them in which every such function does (`exec/windowless.rs`). A figure stays if the model
[keeps the file](#kept-files-and-checks). Other packages that need the part of Windows that shows windows do not work,
among them PyTorch and JAX. The model is told so when it tries.

#### C++ and C

A C++ program takes some seconds to compile, and for a search with many cases that is well spent. You need no compiler
of your own, and Lemma uses none that you have. The first time, it downloads GCC 16.2.0 as part of
[w64devkit](https://github.com/skeeto/w64devkit) from GitHub, 69 MB that take 148 MB on the disk, and says so. In `ask`
you see that before you decide. `lemma tools add cpp` gets it beforehand, for example for a journey. No conversation
downloads it before a program needs it.

- The compiler runs in the same isolation as programs do. It sees the sources, itself and nothing else, so a source
  cannot include a file of yours. The finished program then runs in a new, empty folder, where neither the compiler nor
  the sources are.
- The model chooses C++17, C++20 or C++23, and one of three ways to compile: `fast`, `native` for exactly your
  processor, and `checked`, which ends the program once a signed integer overflows, an index is wrong or something else
  is undefined, and says where that was. For a wrong index of a vector or a string, that is a line of the C++ library
  and not of the program. Unsigned integers wrap around in any case, because C++ says so. `checked` does not look into
  libraries and public source code, and the result says so of source code. The model cannot pass options of its own. C
  is C23.
- `long` has 32 bits, as everywhere on Windows, and 64 on Linux. `rand()` ends at 32767. Lemma tells the model when a
  program or public source code uses one of these. What `std::mt19937` gives has a type of 32 bits and not of 64, so a
  product of two such numbers wraps around earlier. The model hears of that if a program takes such numbers itself.
- Some mathematical functions of both compilers are wrong for some numbers: `sin(1e22)` had no right digit without a
  library, and in `long double` it had none with any. Lemma puts others in their place. `double` and `float` mostly come
  from the C library of Windows, as in Python, and `long double` from libquadmath, which takes several times as long.
  At up to 200,000 points for each function, compared with MPFR, `tgamma` was then off by up to 8 units in the last
  place, and the other usual functions of real and complex numbers by up to 5. This says nothing for certain about any
  other point. Special functions such as `std::cyl_bessel_j` come with GCC, as on Linux, and have fewer right digits. So
  the last digits of the same sum can still differ between C++ and Python.
- Some other things are not as on Linux, and nobody is told. `wchar_t` has 16 bits. `clock()` counts the time that
  passes and not that of the processor. `scanf` can miss the last bit of a `double`, which `std::cin` and `strtod` do
  not. Not every mathematical function sets `errno` or the floating-point flags.
- Global and static variables can take 1.9 GiB in all, whatever a program may use otherwise.
- What was compiled is kept as long as the question goes on, so that running it again is quicker. No other question gets
  it. Before it runs again, Lemma compares it with what the linker has made.
- If a program does not compile, the model reads what the compiler has said and can correct it.

#### Libraries for C++ and C

A C++ program can name public libraries. They come from [MSYS2](https://www.msys2.org), which has some 4,000 packages
built for Windows with one compiler, among them GMP, MPFR, FLINT, NTL, PARI, Eigen, Boost, CGAL, nauty, igraph and
OpenBLAS. Lemma finds out what else a library needs, and what the compiler and the linker have to know about it.

- The names are looked up in a list that Lemma has downloaded as a whole. A name that is not in there never leaves this
  computer. Lemma checks that the list is signed by MSYS2 and not older than the one before it, and compares every file
  with the SHA-256 in the list. repo.msys2.org sees which files you download. Because of that, no name needs a question
  of its own in `auto`.
- Programs with libraries are compiled by the GCC of MSYS2, which has built these libraries. It comes with the first of
  them, another 110 MB that take 275 MB.
- The same names go on to mean the same versions as long as one of them fits. `lemma tools remove --all` forgets them,
  and after that you get what MSYS2 has by then. The model reads which versions a program had, and the record of a
  program has them with their hashes and terms.
- The first time that a Lemma uses a library, it compares all of its files with what they were. In one with more than
  5,000 files, such as Boost, it only looks at the size of the headers. The record of a program says so of such a
  library.
- For one program, at most 48 packages, 300 MB to download and 3 GB on the disk. All together at most 8 GB. Nothing is
  removed by itself.
- A library can fail in there although it works elsewhere, for example because it wants more memory than the program has
  asked for. FLINT needs OpenBLAS, and that needs 3 GiB.

If a library is not there, the model can name **public source code** at GitHub: a repository, a tag or a commit, and
which files belong to the library. Lemma downloads that one archive and compiles these files itself, in the same
isolation. It runs no `configure`, no `make`, no CMake and nothing else that comes with the source, so what needs such a
script to work does not work here. Lemma always asks you first, also in `auto`, because GitHub then learns the name.
`lemma run` cannot ask, but `lemma tools add OWNER/NAME@TAG` gets the code beforehand. A tag goes on to mean the commit
that it meant the first time. If Lemma has to get it again and it is another one by then, it says so and does not use
it. If Lemma cannot read any more what a tag has meant, it stops and says that. An archive may have 100 MB, and all of
this together 4 GB. Neither MSYS2 nor Lemma has looked at such code. What it does when a program uses it stays within
the limits above.

Most of such code was written on Linux. If any of it uses `long` or `rand()`, the model hears of that, and it reads the
first of the compiler's remarks about formats, shifts and numbers that do not fit. Each source is compiled with its own
defines, and the program gets those of all of them, so two of them cannot give one name different values. Assertions
stay on, because a class can be larger with them and then the program has to know that. `NDEBUG` as a define turns them
off for both, and CaDiCaL took up to a fifth less time with it. The record of a program says which commit it was and how
it was compiled, and an [export](#kept-files-and-checks) has the commands for that.

| | |
| --- | --- |
| `lemma tools` | what is here of all this, and how much room it takes |
| `lemma tools add NAME` | gets the compiler (`cpp`), a library such as `gmp` or `eigen3>=3.4`, or source code such as `arminbiere/cadical@rel-2.2.1` before it is needed, and says under which terms it comes |
| `lemma tools remove NAME`, `lemma tools remove --all` | deletes it |

Lemma hands on none of these. They come to your computer from where their authors have put them. If you give a program
to somebody else, the terms of the libraries and the source code in it count for the program as well: PARI, for example,
is under the GPL. A compiler asks for nothing of that kind, but for libquadmath, which is under the LGPL. A program has
it in it if it uses `__float128`, a mathematical function of `long double` or of complex numbers, `tgamma` or `lgamma`.

#### Kept files and checks

A program can leave files that stay: a graph, a table that took long, a figure, a certificate. The model has to say
before the program runs which files these are and how large each may get. Only a program that has completed leaves any.
A kept file never changes. It has an ID such as `art-441134b6630d` and its SHA-256, and later programs can read it. The
model learns its name, its ID and its size, and of its content only what a program prints.

With each file Lemma writes down where it comes from: the text of the program, the versions of Python and of the
packages with their hashes, the files that it has read, its limits, how it has ended and what it has printed. It does so
for every program, also for those that have failed. A program that uses random numbers gives the same again only if its
text sets the seed, and one in Python that depends on the order of a set of words can give something else each time.

- Programs can leave up to 1,024 MB in all without a question. Before it can become more, Lemma asks you, also in
  `auto`, and `lemma run` refuses. One file has at most 8 GiB, and so have all that one program leaves, at most 16.
  Lemma starts nothing that would leave less than 2 GiB of the disk free. While a program writes, Lemma only watches how
  much that is: it ends one that has written more than 2 GiB and twice what it has announced.
- They are below Lemma's own folder, in `artifacts`. **Nothing there is removed by itself**, however large it is. `lemma
  artifacts` says how much there is. `lemma delete` tells you if a conversation has left something, and removes it
  together with the conversation only with `--anyway`. What `lemma run --compute` has left belongs to no conversation,
  and `lemma artifacts remove` removes it.
- Lemma sends none of these files to a provider or a search, and a host gets only those of its own profile. But what a program prints goes to the provider,
  also if it has read that in a file of yours that you have added.

**A program of a model is no check of what the model says.** For that, Lemma has checkers of its own. A model can name
one of them and two kept files. It cannot change what the checker does or add another one. A checker runs in the same
isolation as programs do, alone and with nothing but these two files. Only Lemma's own half of `refutation` is a part of
Lemma itself: it runs outside of the isolation and does nothing but read the two files. There are four:

| Checker | What it accepts |
| --- | --- |
| `coloring` | that no two neighbors in this graph have the same color, with at most `k` colors, one for each vertex |
| `assignment` | that this solution makes every clause of this [formula](#formulas) true. A variable that the solution does not name counts for nothing: if a clause depends on it, the solution is refused |
| `refutation` | that this LRAT proof shows that this formula has no solution. Two checkers have to accept it that were written independently of each other: a part of Lemma, and cake_lpr. If they do not agree, or one of them runs out of memory or time, there is no result. The formula has to be in the form in which `solve_sat` keeps it, because both read that in the same way: the line `p cnf` with the right numbers, then one clause in each line, one blank between two numbers, and no comments |
| `coloring_encoding` | that this formula has a solution exactly if this graph has a coloring with at most `k` colors, where variable `(v-1)*k+c` says that vertex number `v` has the color `c`. The formula has to consist of the clauses for that and nothing else, so a formula that says the same in another way is refused as well |

For `coloring`, a graph is a file such as `{"vertices": [1, 2, 3], "edges": [[1, 2], [2, 3]], "k": 2}`, and the colors
are one such as `{"colors": [1, 2, 1]}`, from 1 to `k`, in the order of the vertices. A formula is in DIMACS CNF, a
solution is a line such as `v 1 -2 3 0`, and a proof is in LRAT, as text or in its binary form.

What was accepted holds for exactly these two files. Each check says what it has found and what nobody has checked, for
example whether this is the graph that you have asked about. If an answer cites such a check, the line below it says
what was checked, and that nobody has looked at whether the answer follows from it. If you change your question while
the model works, a check counts only once the model has asked for it again. If a question goes on after Lemma was closed,
Lemma makes the checks from before that its answer cites again, and only then do they count. For that the model has to be
allowed to run programs, and for a proof in Lean without asking you each time. A checker that runs out of time, is
stopped or says something unexpected has accepted nothing. That a witness is rejected says that this one is wrong, and
not that there is none.

| | |
| --- | --- |
| `/artifacts`, `/evidence` | what was kept and what was checked in this conversation |
| `lemma artifacts` | the same for everything, `lemma artifacts ID` for one thing with where it comes from |
| `lemma artifacts add FILE` | keeps a copy of a file of yours, so that a program can read it. Tell the model its ID |
| `lemma artifacts remove ID` | removes a file. Its record stays |
| `/verify ID`, `lemma verify ID` | has the same checker look at the same files again. For a file, compares it with its SHA-256. This runs no program of a model, except for a [proof in Lean](#proofs-in-lean): Lean reads its source again and runs what is in it, in the same isolation, also with `read-only` |
| `lemma verify CHECKER ID ID` | has a checker look at two files of your choice, such as `lemma verify refutation FORMULA PROOF` |
| `lemma export ID` | writes one of these, or all of a conversation, to a new folder: files, programs, checkers, records and hashes, with a text that says how anybody can check them without Lemma |

A script can read from `lemma verify` how that has ended: 0 if it was accepted or the file is what it was, 1 if it was
rejected or the file is not, 2 if the words make no sense, 3 if there is no result or nobody could read what Lemma had
to say, and 130 after Ctrl+C.

None of these needs an account or asks a model. To run a program again is something else than to check its result again.
Lemma does the first only if the model or you ask for it in a conversation. In an export, programs are text files, and
nothing in it runs by itself. It has no word of the conversation, but the programs and what they have printed can say a
lot about it.

#### Formulas

Many finite questions can be written as a formula: whether a graph has a coloring, whether pigeons fit into holes,
whether a schedule exists. If your Lemma [came with it](#with-python), the model can give such a formula to the SAT
solver CaDiCaL. The solver finds a solution, or it finds a proof that there is none, or it runs into a limit.

**Lemma does not believe the solver.** It has the checker `assignment` look at a solution, and `refutation` at a proof.
Only if that accepts them does the model read "satisfiable" or "unsatisfiable", with the ID of the check. If it does
not, the model reads that nobody has confirmed what the solver says. A limit that was reached means nothing, in either
direction.

**What was checked is the formula, and not your question.** A mistake in the program that writes the formula gives a
certain answer to something else. The model has to say what the variables mean, and Lemma writes that down word for word
as something that nobody has checked. For colorings of a graph, `coloring_encoding` closes this gap. For everything
else, look at how the formula was made, and at whether it gives the right answer in small cases that you know. If a
search was split into parts, one more formula has to show that the parts cover everything.

- Lemma keeps the formula, as it has written it for the solver, and the solution or the proof, with the version of the
  solver, its options and the limits. The same formula with the same seed gives the same proof.
- A formula has at most 2,000,000 variables and 16,777,216 numbers, counting each literal and the end of each clause,
  and its file at most 256 MiB. Lemma needs up to about 300 MB of memory for one of that size. A larger one is turned
  down.
- The model chooses the time, up to an hour, the memory, up to 8 GiB, and how large a proof may get, up to 4 GiB. A
  proof can be much larger than its formula. If more than 1,024 MB could stay for good, Lemma asks you first.
- The check comes after that time and is no part of it. For a solution it takes at most 15 minutes. For a proof each of
  the two checkers has up to half an hour.
- The solver and cake_lpr run in the isolation of programs and see nothing but the formula and the proof. They only read
  data, so they run without a question in `ask` as well, and not at all in `read-only`.
- The authors of cake_lpr have proved about its machine code that it accepts no wrong proof. Lemma has not examined
  that. It does not cover the files that connect this machine code to Windows, their compiler, Windows itself or your
  computer.

#### Proofs in Lean

[Lean](https://lean-lang.org) is a language in which a computer can follow a proof step by step. A model can write a
proof in it, and Lemma can have that checked. You have to want this twice: once to get Lean, and once to let the model
use it. Until then nothing of it is downloaded, started or said to a model.

```powershell
lemma tools add lean                            # Lean 4.37.1: 688 MB to download, 2.6 GB on the disk
lemma tools add mathlib                         # all of its library Mathlib: 482 MB more, 6.5 GB on the disk
lemma tools add mathlib Mathlib.Tactic.Ring     # or only what these modules need, here 71 MB and 0.7 GB
```

Then `/lean on` lets the model use it, now and in later conversations, and `lemma run --compute --lean` does for one
question. `lemma tools` shows what is here, and `lemma tools remove lean` or `mathlib` deletes it. All of it comes from
github.com and cache.mathlib.org, each file has to have the SHA-256 that this Lemma knows, and nothing is installed
anywhere else. If you have a Lean of your own, Lemma neither needs nor touches it. In its own copy Lemma changes one
file, `libInit_shared.dll`: it asks for parts of Windows that show windows, and those do not exist in the isolation.

What has come of a download stays if it breaks off or you stop it, and the next try goes on from there. Reading 9 GB
before each start would take too long, so there Lemma compares the programs with their SHA-256 and all other files only
by name and size: it does not notice a changed module of the same size. `lemma tools add lean` and `lemma tools add
mathlib` read every file that is here and replace what is not as it was. The programs of Lean cannot open files with a
long path. So the path of Lemma's own folder can have at most 119 characters for Lean, and 98 for all of Mathlib.

For each proof the model gives the statement in Lean, the definitions that it needs, what it is supposed to say in
words, and the source with the proof. Lean runs what is in a source while it reads it. So this counts as a program: it
runs in the same isolation, `ask` shows you all of it before, and `read-only` allows none. What comes of it is one of
these:

| | What it means, and what not |
| --- | --- |
| Lean did not get to the end, or does not accept the source | Nothing is known about the statement |
| The proof is not complete | A goal is open, or the source says `sorry`. Nothing is proven |
| Lean finds no error in the source | It may prove something else than the statement |
| It rests on other axioms | The statement follows from something that nobody has checked. `native_decide` adds such an axiom |
| Two other checkers accept the proof | The theorem proves the statement as Lean reads it, with its definitions and down to the three axioms that everybody uses in Lean |

Only the last one is [evidence](#kept-files-and-checks) that an answer can rest on. A source can deceive Lean, so Lemma
does not believe what Lean says about it. The statement and its definitions are read apart from the source, and two
other programs, con-ron and nanoda, go through the whole proof. con-ron and Lemma itself then compare what is proven
with that statement, each in its own way. Both programs come with Lean. The authors of con-ron say that a model has
written its code, and they make no claim of high assurance, which is one more reason to ask both.

The statement and the definitions are words of the model as well. So nothing in them may run a program, leave something
open, or change what other words mean: Lean stops at the first part that is not on a short list of ordinary ones, there
are no comments in a statement, an instance can only be for a type that is defined there, and none can be a coercion. A
statement can also not bring in an instance that nobody sees, and neither it nor a definition can have letters that look
like others, except for some that people need, such as ν beside v. What a definition says is still up to the model. A
`Prime` of its own can be anything, and with `let _ := own` a sum inside of it can be another one than usual. So the
result names the words that the model has defined, those in the statement first and without exception, and the text of
all of them stands below it.

**Whether the statement says what you mean, only you can decide.** A proof of a statement that is weaker than your
question, or that uses a word in another sense, is a correct proof of something else. So read the statement and the
meaning next to it. You find both in `/evidence`, with the definitions and with what nanoda has read as the statement,
and `lemma verify ID` has all of it checked once more, without a model. If the source, the statement or its meaning
changes, it needs a check of its own. Numbers without a type are natural numbers in Lean, so `2 / 3 * 3 = 0` is true.

A proof that needs a few modules of Mathlib takes about 20 seconds and up to 2.5 GB of memory. With `import Mathlib` it
takes about 45 seconds and 5 GB, or more than two minutes and 7 GB if the statement rests on as much as an integral
does, and the first time a minute more. The model says how long Lean may take for its source, up to 5 minutes, and how
much memory, up to 8 GB. The other steps have limits of their own: two and a half minutes more for the statement and its
comparison, and 5 minutes for each checker and each text that the checkers get. `lemma export ID` writes all of it down
so that anybody who has Lean can check it without Lemma. There are no projects with several files, no other packages and
no editor. The cache of Mathlib sees which modules you get, and your address on the internet.

### Helpers

The model can have somebody help it while it works on your question. That is **off** until you turn it on with
`/delegation`. With `ask` you decide about each helper before it begins, with `auto` the model does. It has nothing to
do with Persist: each of the two works with and without the other.

A helper is the same model with the same payer, in a fresh conversation. There are three kinds:

| | What it gets | What it is for |
| --- | --- | --- |
| Explorer | A task in the model's own words, and the kept files that the model names | A search for counterexamples, another approach, a computation |
| Independent solver | Your question alone, word for word, with what you have added to it. Nothing that the model has thought, written, looked up or computed, and no files but those that you have brought | A second solution that owes nothing to the first |
| Reviewer | Your question, and what you had asked before if it needs that, the answer exactly as it stands, and what checks have found about what it cites | Looking for errors |

The model has to write its own answer down before it reads what a solver has found, so both are fixed before either
knows the other. A reviewer looks at an answer once, and once more after the model has changed it. After that the model
finishes and says what is still open. Lemma says so as well below the answer, as long as an objection is not settled.

**Two that agree prove nothing.** They are the same model and can make the same mistake. A reviewer that finds nothing
wrong can have missed it, and one that objects can be mistaken. So none of that ever counts as a check, and `/evidence`
keeps the kinds apart: what a checker has accepted, what a model has looked at, what is disputed, and what nobody has
come to a result about. If a helper has had something checked, it stands there as asked for by that helper, and the model
has to have it checked itself before its answer can cite it.

One helper works at a time, and a helper has no helpers. All of them share what your question may use. With helpers
on, every question has the limits of `/limits`, with or without Persist: up to 15 minutes, 24 requests and, with an
API key, $2.00, unless you have changed them. A limit in dollars keeps the [web](#the-web) off. The last request is
kept for the model that answers you, and so is a third of the time that was left when a helper began. A helper may do
what you allow the model to do and no more. With `ask` for programs, you see its programs as well. If you take
something back, that counts at once.

You can go on writing meanwhile. `/stop` and `/pause` are for everybody who works on the question. If you add
something to it, a helper that works on the question as it was begins nothing more, and what it has found is marked as
being about that. When the answer is there, whoever still works is stopped, and nothing begins again by itself, also
not after a crash. `/agents` shows each helper with its task, what it is doing, its requests and its objections, and
`/agents solver-1` shows its whole report once the answer is there. None of these commands sends anything.

`/verify` has a reviewer look at the last answer without turning anything on. It is a new question with the usual
limits, and Lemma asks you first.

Helpers cost what they use. For most questions one model is enough.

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

`--delegation` lets the model have [helpers](#helpers) for this one question. The question then has the limits of
`/limits` unless you set others. Nothing of it is kept, and your own choice stays as it is. The answer comes in one
piece at the end, and what the model has written before that goes to standard error. If a limit ends the question before
there is an answer, everything goes to standard output:

```powershell
lemma run --delegation --max-requests 6 "Is every group of order 45 abelian?"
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
| `supported` | The answer cites something that a [check](#kept-files-and-checks) has accepted, which can happen with `--compute`. Whether the answer follows from that was not checked, and nothing else in it either |
| `unverified` | A whole answer that only the model vouches for, or one that a check has rejected |
| `partial` | The model says that a part is settled and the rest is open |
| `blocked` | The model says that it cannot go on, or its last replies got no further |
| `limit` | The time, the requests or the money ran out. What there is may be incomplete |
| `interrupted` | The reply broke off, or nobody could read it. It may still count toward your usage |
| `stopped` | You stopped it, or nothing would take the answer |
| `refused` | The model declined |
| `incomplete` | The reply had no words, or it ended early, for example at the longest one that the model may write |
| `paused`, `failed` | Something else is in the way, such as a limit of your plan, a missing connection or a request that the provider turned away. The message says what |

An answer is drawn for reading: headings, lists, quotes, links, tables in boxes, and programs in Python, Rust, C, C++,
Lean, JSON, PowerShell and Bash with a few quiet colors. Mathematics stays exactly as the model wrote it, and what has no
clear form stays as it is. A file that changes shows its new lines after `+` in violet and the old ones after `-` in amber.
Only the look is different. `lemma history ID`, `lemma run` and everything that goes into a file or to another program have
the text of the model with all its marks.

Set `LEMMA_THEME` to `dark` or `light` if the colors do not suit your terminal. With `NO_COLOR` there are none, and
the marks of the text stay. With `LEMMA_THEME=lines` the conversation goes on line by line instead of having a place to
write at the bottom, which suits screen readers, and `plain` is the same without colors. There `/now` does what
Ctrl+Enter does otherwise.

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

If an answer cites something that a check has accepted, Lemma says so below it, together with what exactly was checked.
Whether the answer follows from that is for you to judge. A proof that only the model vouches for stays "Not verified",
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
- What the model reads in [your files](#your-files) goes to the provider as well, and stays in the conversation. Lemma
  remembers in `cli\folders.json` what you have said about which folder, and keeps in `cli\changes` what `/undo` needs.
  These copies are not encrypted. They go when you delete the conversation.
- [Files that a program keeps](#kept-files-and-checks) are in `artifacts` in Lemma's folder, together with the text of
  every program, what it has printed and what was checked. None of it is encrypted. It stays until you remove it.
- When a program needs a [package](#packages) that is not on your computer, Lemma asks pypi.org for it and downloads it from
  files.pythonhosted.org. Packages are in `packages` in Lemma's folder.
- When a C++ program needs [a compiler, a library or source code](#c-and-c) that is not on your computer, Lemma
  downloads it from GitHub (github.com, codeload.github.com and githubusercontent.com) or from repo.msys2.org. They
  learn your address on the internet and which files Lemma wants. Tools are in `tools` in Lemma's folder.
- [Lean and Mathlib](#proofs-in-lean) come from GitHub and cache.mathlib.org, and only after `lemma tools add`.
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
key of its own, from OpenAI or, with `--provider anthropic`, from Anthropic. It cannot use the account or the key
that you have set up for yourself, and it cannot see your conversations. `lemma key set --profile NAME --provider openai`
saves one, and `status` and `remove` in the place of `set` look for it and delete it. [The protocol](docs/protocol.md)
can start, stop and follow runs, save conversations for hosts that ask for that, let a model read and change what is
open in a host that offers it, and let it search for questions that contain nothing private.

A host can also have all that this page describes for the terminal: programs in the same isolation, kept files and
checks, packages, a compiler and Lean, and helpers. It has to ask for that, and it says with each question what is
allowed. Your own choices in the terminal count for nothing there. What programs leave for a host belongs to that host, and
only packages and compilers are shared. If a maker may offer that, their program can start Lemma with
`--allow-chatgpt "ITS OWN NAME"`, and then its users can sign in with ChatGPT for it. That is a sign-in of its own. A build
without default features has no such option.

Such a program can also let the model search and read its PDF files and look at their pages, and it can have a question go on
without a limit for requests. It can have its users see what a program needs, with about how large that is, before anything
is downloaded. All of that is only for programs that ask for it. In the terminal a question still has 24 requests, and the
model still cannot read a PDF by itself.

To bring Lemma along with another program, `packaging\windows\host.ps1` makes a folder that is complete and says in
`manifest.json` what is in it. The protocol may still change.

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

If `LEMMA_PYPI` names another folder, for packages, the same command also runs the tests with NumPy, SciPy, SymPy,
mpmath and Matplotlib. They are the only ones that need the internet: the first time they download about 80 MB from
PyPI. If `LEMMA_TOOLS` names a folder with the archive of w64devkit, the list `ucrt64.db` of MSYS2 with its signature,
the packages that the tests use, and the source code of CaDiCaL as `arminbiere.cadical-rel-2.2.1.tar.gz`, it also runs
those with a compiler. With the archive of Lean and a folder `ltar` with files from the cache of Mathlib in
`LEMMA_LEAN`, it runs those with Lean. `LEMMA_LARGE` adds some that take long and need many gigabytes of the disk.

## License

[Apache-2.0](LICENSE). The components in the Windows executable are listed in
[THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt), those of `lemma-exec.exe` in
[exec/THIRD-PARTY-NOTICES.txt](exec/THIRD-PARTY-NOTICES.txt), those of its Python in
[exec/PYTHON-NOTICES.txt](exec/PYTHON-NOTICES.txt) and those of the solver in
[exec/SAT-NOTICES.txt](exec/SAT-NOTICES.txt).

The names of the most downloaded packages in `exec/known-packages.txt` are made from
[top-pypi-packages](https://hugovk.dev/top-pypi-packages), [Release 2026.12](https://doi.org/10.5281/zenodo.24709135), by
Hugo van Kemenade and others, under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Lemma has kept only the names
and sorted them.
