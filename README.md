# Lemma

A small, fast command-line agent for research conversations. Written in Rust.

You talk to a model in your terminal and pay with your ChatGPT plan or your own OpenAI API key. With Persist, Lemma
keeps working on a question across several attempts instead of stopping at the first answer.

This is an early version. The model answers from what it knows: Lemma has no search, file or computation tools yet, so
it cannot check a result for you. Conversations are not saved.

## Install

Lemma runs on Windows. Building it takes [Rust](https://rustup.rs) 1.96 or later and the Visual C++ build tools.

```powershell
cargo build --release --locked
target\release\lemma
```

For a program that also starts on computers without the Visual C++ runtime, set
`$env:RUSTFLAGS = "-C target-feature=+crt-static"` first.

## Use

`lemma` starts a conversation. The first time, it asks who pays and which model should answer. You can type the next
message while an answer is still coming. Lemma sends it once that answer is complete.

| Command | Effect |
| --- | --- |
| `/persist`, `/persist off` | Keep working on the next question until it is settled, or not |
| `/stop` or Ctrl+C | Stop the current answer |
| `/model`, `/effort` | Choose the model and how much it thinks |
| `/account`, `/logout` | See or change who pays, sign out or delete the key |
| `/help`, `/quit` | List the commands, leave |

With Persist, a question gets up to 15 minutes and 24 requests.

`lemma run` answers one prompt. Only the answer goes to standard output.

```powershell
lemma run "Is every group of order 15 cyclic?"
lemma run --persist --time 15m --max-requests 10 "Find a counterexample."
Get-Content -Raw -Encoding UTF8 question.txt | lemma run -
```

PowerShell can change characters such as ℚ on their way through a pipe or into a file. This line keeps them as they are
until you close the window:

```powershell
$OutputEncoding = [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
```

`--persist` has the same limits unless you set others. `lemma run` exits with 0 after an answer, 1 if the answer could
not be completed, 2 if nothing could start and 130 if you stopped it. `lemma --help` lists all options.

Set `LEMMA_THEME` to `dark`, `light` or `plain` if the colors do not suit your terminal. `NO_COLOR` works too.

## Who pays

- **ChatGPT plan.** Questions that you ask in Lemma use what your plan includes, or your credits balance if your
  ChatGPT settings allow that. See and manage it at <https://chatgpt.com/settings/usage>.
- **OpenAI API key.** OpenAI bills the owner of the key.

Lemma itself is free. It shows who pays above every prompt and never changes that on its own, also not when a limit is
reached. Nothing is sent twice. You can limit a run by time and by number of requests. A limit in dollars does not exist
yet, so `--max-cost` is refused.

## Privacy

- Your messages, and what Lemma adds to them, go to OpenAI and nowhere else. Lemma has no telemetry and no update check.
  It asks OpenAI not to keep answers for later retrieval. What else OpenAI keeps is a matter of
  [its own terms](https://openai.com/policies/).
- To use a ChatGPT plan, you sign in on OpenAI's page in your browser. Lemma receives your email address, an account
  number and tokens that it may use on your behalf. It never sees your password. OpenAI receives the name Lemma CLI and
  a random number that stands for this computer.
- Accounts and keys stay in `%LOCALAPPDATA%\Lemma`, encrypted by Windows so that only your user account can read them.
  Set `LEMMA_HOME` to keep them elsewhere, in a folder that nobody else can change.
- `/logout` ends the session at OpenAI and removes it here, or deletes the saved key. You can also disconnect Lemma in
  ChatGPT's settings. To remove everything, log out and delete that folder.

## Other programs

`lemma serve --stdio` lets another program talk to Lemma in lines of JSON. Such a program needs an OpenAI API key of its
own. It cannot use a ChatGPT plan or the key that you saved for yourself, and it is told so if it tries. There is no
command yet to save a key for another program, and the protocol may still change.

```text
→ {"v":1,"op":"hello","id":"h1"}
← {"v":1,"event":"ready","id":"h1","demo":false,"durable":false,"auth_methods":["api_key"],"capabilities":["start","stop","shutdown"]}
→ {"v":1,"op":"start","id":"s1","prompt":"hello"}
← {"v":1,"event":"error","id":"s1","code":"api_key_required","retryable":false}
```

## Development

```powershell
cargo test --locked
cargo test --locked --no-default-features
cargo run --features demo -- --demo
```

The tests contact nobody. The demo is a scripted model for trying Lemma without an account. A build without default
features leaves out ChatGPT plans and works with API keys only.

## License

[Apache-2.0](LICENSE). The components in the Windows executable are listed in
[THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).
