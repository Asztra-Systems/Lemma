//! The executable's entry point: reads the arguments and starts exactly what they ask for.

use std::ffi::OsString;
use std::io::{self, BufReader, IsTerminal, Read, Write};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crate::chat;
use crate::connect::{self, Auth, Connection, Services};
use crate::engine::Limits;
use crate::once::{self, Once, note};
use crate::screen::{self, Place};
use crate::stdio::{self, Host};

#[cfg(feature = "chatgpt")]
const PAYERS: &str = "  --auth chatgpt|api-key      Choose who pays, among what is already set up\n";
/// There is nothing to choose.
#[cfg(not(feature = "chatgpt"))]
const PAYERS: &str = "";
const NO_PLACE: &str = "There is no place for settings. Set LEMMA_HOME to a full path.";
/// Larger than any prompt a model accepts.
const PROMPT_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, PartialEq)]
enum Command {
    Help,
    Version,
    Chat { demo: bool },
    Run { options: Options, prompt: Prompt },
    Serve { demo: bool, profile: Option<String> },
}

#[derive(Debug, Default, PartialEq)]
struct Options {
    demo: bool,
    auth: Option<Auth>,
    persist: bool,
    requests: Option<u32>,
    time: Option<Duration>,
}

#[derive(Debug, PartialEq)]
enum Prompt {
    Given(String),
    Piped,
}

pub fn main() -> i32 {
    run(std::env::args_os().skip(1), Services::real)
}

/// Runs the command. `services` is called once something has to be read, stored or sent, and never before.
pub fn run(arguments: impl Iterator<Item = OsString>, services: fn() -> io::Result<Services>) -> i32 {
    quiet_panics();
    let command = match parse(arguments) {
        Ok(command) => command,
        Err(message) => {
            note(&format!("{message}\nTry `lemma --help`."));
            return 2;
        }
    };
    match command {
        Command::Help => print(&help()),
        Command::Version => print(concat!("lemma ", env!("CARGO_PKG_VERSION"), "\n")),
        // A prompt that arrives through a pipe is one prompt, never a list of commands.
        Command::Chat { demo } if !io::stdin().is_terminal() => {
            answer(&Options { demo, ..Options::default() }, Prompt::Piped, services)
        }
        #[cfg(feature = "demo")]
        Command::Chat { demo: true } => chat::run(Some(connect::demo()), None),
        Command::Chat { .. } => match services() {
            Ok(services) => {
                let services = shared(services);
                let status = chat::run(None, Some(services.clone()));
                settle(&services);
                status
            }
            Err(_) => {
                note(NO_PLACE);
                2
            }
        },
        Command::Run { options, prompt } => answer(&options, prompt, services),
        Command::Serve { demo, profile } => serve(demo, profile, services),
    }
}

fn help() -> String {
    let Limits { requests, time } = Limits::standard(true);
    let minutes = time.unwrap_or_default().as_secs() / 60;
    format!(
        "\
Lemma, a command-line agent for research conversations.

Usage:
  lemma                       Start a conversation
  lemma run [OPTIONS] PROMPT  Answer one prompt and exit
  lemma run [OPTIONS] -       Read the whole prompt from standard input
  lemma serve --stdio         Serve a host program over standard streams

Options for run:
{PAYERS}  --persist                   Keep working until the question is settled, for
                              up to {minutes} minutes and {requests} requests unless set below
  --time 15m                  End the run after this long (s, m, h, up to 24h)
  --max-requests N            End the run after N model requests
  --                          Needed before a prompt that starts with a hyphen

Options for serve:
  --profile NAME              Use the API key saved for this host program

  -h, --help                  Show this help
  -V, --version               Show the version
"
    )
}

/// Panic messages can quote the text being handled, so only the location is reported.
pub fn quiet_panics() {
    std::panic::set_hook(Box::new(|panic| {
        let place = panic.location().map(|place| format!(" at {}:{}", place.file(), place.line()));
        note(&format!("internal error{}", place.unwrap_or_default()));
    }));
}

fn print(text: &str) -> i32 {
    let mut stdout = io::stdout().lock();
    i32::from(stdout.write_all(text.as_bytes()).and_then(|()| stdout.flush()).is_err())
}

fn answer(options: &Options, prompt: Prompt, services: fn() -> io::Result<Services>) -> i32 {
    crate::os::on_interrupt(None);
    let (connection, services) = match connect(options.demo, options.auth, services) {
        Ok(connected) => connected,
        Err(message) => {
            note(&message);
            return 2;
        }
    };
    if options.demo {
        note("demo, replies are scripted and no model is connected");
    }
    let prompt = match prompt {
        Prompt::Given(prompt) => prompt,
        Prompt::Piped => match read_prompt(io::stdin().lock()) {
            Ok(prompt) => prompt,
            Err(message) => {
                note(message);
                return 2;
            }
        },
    };
    if let Some(auth) = connection.auth {
        note(&screen::Look::Plain.own(&format!("{} · {}", connection.name, auth.billing()[0])));
    }
    let mut limits = Limits::standard(options.persist);
    limits.requests = options.requests.unwrap_or(limits.requests);
    limits.time = options.time.or(limits.time);
    let status = once::run(Once { prompt, persist: options.persist, limits, counts: options.demo }, connection);
    if let Some(services) = services {
        settle(&services);
    }
    status
}

/// Shares the services and sees to it that a closing window does not cut off a renewal.
fn shared(services: Services) -> Arc<Services> {
    let services = Arc::new(services);
    #[cfg(feature = "chatgpt")]
    {
        let services = services.clone();
        crate::os::on_close(Box::new(move || {
            services.chatgpt.settle(Duration::from_millis(4500));
        }));
    }
    services
}

/// Leaving during a renewal would lose the session that it brings.
fn settle(services: &Services) {
    #[cfg(feature = "chatgpt")]
    if !services.chatgpt.settle(Duration::from_millis(500)) {
        note("Finishing the renewal of your sign-in. Press Ctrl+C to leave without it.");
        // Somebody may still be holding the keys that have ended everything else.
        crate::os::on_interrupt(Some(Box::new(|| {
            if !crate::os::is_held() {
                std::process::exit(130);
            }
        })));
        services.chatgpt.settle(crate::chatgpt::RENEWAL);
    }
    #[cfg(not(feature = "chatgpt"))]
    let _ = services;
}

/// The connection that was chosen before, and what has to outlive it.
fn connect(
    demo: bool,
    auth: Option<Auth>,
    services: fn() -> io::Result<Services>,
) -> Result<(Connection, Option<Arc<Services>>), String> {
    #[cfg(feature = "demo")]
    if demo {
        return Ok((connect::demo(), None));
    }
    let _ = demo;
    let services = shared(services().map_err(|_| NO_PLACE)?);
    match connect::chosen(&services, auth).and_then(|(auth, choice)| connect::open(&services, auth, &choice)) {
        Ok(connection) => Ok((connection, Some(services))),
        Err(failure) => Err(screen::failure(&failure.code, failure.detail.as_deref(), Place::Shell)),
    }
}

fn read_prompt(input: impl Read) -> Result<String, &'static str> {
    let mut bytes = Vec::new();
    input.take(PROMPT_BYTES + 1).read_to_end(&mut bytes).map_err(|_| "Standard input could not be read.")?;
    if bytes.len() as u64 > PROMPT_BYTES {
        return Err("The prompt on standard input is too large.");
    }
    let text = String::from_utf8(bytes).map_err(|_| "The prompt on standard input is not UTF-8 text.")?;
    let text = text.strip_prefix('\u{feff}').map(str::to_owned).unwrap_or(text);
    if text.trim().is_empty() { Err("The prompt on standard input is empty.") } else { Ok(text) }
}

fn serve(demo: bool, profile: Option<String>, services: fn() -> io::Result<Services>) -> i32 {
    let opened = OnceLock::new();
    let host = Host {
        demo,
        auth_methods: if demo { &[] } else { &["api_key"] },
        open: Box::new(move |start| {
            #[cfg(feature = "demo")]
            if demo {
                return if start.auth.is_none() { Ok(connect::demo()) } else { Err("auth_not_allowed") };
            }
            let services = || opened.get_or_init(|| services().ok()).as_ref();
            connect::host(services, profile.as_deref(), start.auth.as_deref())
        }),
        clock: Arc::new(Instant::now),
        give_up: || std::process::exit(1),
    };
    stdio::serve(BufReader::new(io::stdin()), io::stdout(), host)
}

fn parse(arguments: impl Iterator<Item = OsString>) -> Result<Command, String> {
    let mut arguments = arguments
        .map(|argument| argument.into_string().map_err(|_| "An argument is not valid Unicode.".to_owned()))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .peekable();
    match arguments.peek().map(String::as_str) {
        Some("help") => Ok(Command::Help),
        Some("run") => {
            arguments.next();
            parse_run(arguments)
        }
        Some("serve") => {
            arguments.next();
            let (mut stdio, mut demo, mut profile) = (false, false, None);
            while let Some(argument) = arguments.next() {
                match argument.split_once('=').map_or((argument.as_str(), None), |(name, value)| (name, Some(value))) {
                    ("-h" | "--help", None) => return Ok(Command::Help),
                    ("--stdio", None) => stdio = true,
                    ("--demo", None) => demo = has_demo()?,
                    ("--profile", value) => {
                        let name = value.map(str::to_owned).or_else(|| arguments.next()).unwrap_or_default();
                        if !connect::is_profile(&name) {
                            return Err(
                                "--profile takes a name of up to 64 lowercase letters, digits and hyphens.".into()
                            );
                        }
                        profile = Some(name);
                    }
                    _ => return Err(unexpected(&argument)),
                }
            }
            match profile {
                _ if !stdio => Err("`lemma serve` needs --stdio.".into()),
                Some(_) if demo => Err("The demo needs no key, so it takes no --profile.".into()),
                profile => Ok(Command::Serve { demo, profile }),
            }
        }
        _ => {
            let mut demo = false;
            for argument in arguments {
                match argument.as_str() {
                    "-h" | "--help" => return Ok(Command::Help),
                    "-V" | "--version" => return Ok(Command::Version),
                    "--demo" => demo = has_demo()?,
                    _ => return Err(unexpected(&argument)),
                }
            }
            Ok(Command::Chat { demo })
        }
    }
}

fn parse_run(mut arguments: impl Iterator<Item = String>) -> Result<Command, String> {
    let mut options = Options::default();
    let mut prompt = None;
    let mut literal = false;
    while let Some(argument) = arguments.next() {
        if literal || argument == "-" || !argument.starts_with('-') {
            let given = if argument == "-" && !literal { Prompt::Piped } else { Prompt::Given(argument) };
            if prompt.replace(given).is_some() {
                return Err("`lemma run` takes one prompt. Put it in quotes.".into());
            }
            continue;
        }
        let (name, attached) = match argument.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (argument.as_str(), None),
        };
        let mut value = || attached.clone().or_else(|| arguments.next()).ok_or(format!("{name} needs a value."));
        match name {
            "--time" => {
                let value = value()?;
                options.time = Some(
                    duration(&value).ok_or(format!("--time takes a length such as 15m, up to 24h, not {value}."))?,
                );
            }
            "--max-requests" => {
                let value = value()?;
                let requests = value.parse().ok().filter(|requests| *requests > 0);
                options.requests =
                    Some(requests.ok_or(format!("--max-requests takes a number above 0, not {value}."))?);
            }
            "--auth" => {
                options.auth = Some(match value()?.as_str() {
                    "api-key" => Auth::ApiKey,
                    #[cfg(feature = "chatgpt")]
                    "chatgpt" => Auth::ChatGpt,
                    #[cfg(feature = "chatgpt")]
                    value => return Err(format!("--auth takes chatgpt or api-key, not {value}.")),
                    #[cfg(not(feature = "chatgpt"))]
                    _ => return Err("This build uses API keys only.".into()),
                });
            }
            "--max-cost" => {
                return Err("Lemma cannot enforce a cost limit yet. Use --max-requests or --time.".into());
            }
            _ if attached.is_some() => return Err(unexpected(&argument)),
            "--" => literal = true,
            "--demo" => options.demo = has_demo()?,
            "--persist" => options.persist = true,
            "-h" | "--help" => return Ok(Command::Help),
            _ => return Err(unexpected(&argument)),
        }
    }
    match prompt {
        Some(_) if options.demo && options.auth.is_some() => Err("The demo is free, so it takes no --auth.".into()),
        Some(Prompt::Given(prompt)) if prompt.trim().is_empty() => Err("The prompt is empty.".into()),
        Some(prompt) => Ok(Command::Run { options, prompt }),
        None => Err("`lemma run` needs a prompt, or - to read it from standard input.".into()),
    }
}

fn unexpected(argument: &str) -> String {
    format!("Unknown command or option: {argument}")
}

fn has_demo() -> Result<bool, String> {
    if cfg!(feature = "demo") { Ok(true) } else { Err("This build has no demo. Build it with --features demo.".into()) }
}

/// Whole seconds, minutes or hours, up to a day.
fn duration(text: &str) -> Option<Duration> {
    let unit = match text.chars().next_back()? {
        's' => 1,
        'm' => 60,
        'h' => 3600,
        _ => return None,
    };
    let seconds = text[..text.len() - 1].parse::<u64>().ok()?.checked_mul(unit)?;
    (1..=86_400).contains(&seconds).then(|| Duration::from_secs(seconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(line: &str) -> Result<Command, String> {
        parse(line.split_whitespace().map(OsString::from))
    }

    #[test]
    fn help_fits_its_screen_and_its_build() {
        for line in ["help", "--help", "-h", "run --help", "run --persist -h", "serve --help", "serve --stdio -h"] {
            assert_eq!(parsed(line), Ok(Command::Help), "{line}");
        }
        let help = help();
        assert_eq!(help.lines().find(|line| line.len() >= 80), None);
        assert_eq!(help.contains("--auth"), cfg!(feature = "chatgpt"), "{help}");
        assert!(help.contains("15 minutes and 24 requests") && help.contains("\n  --  "), "{help}");
        let refusal = |line| parsed(line).unwrap_err();
        assert!(refusal("run --time 25h hello").contains("up to 24h"));
        assert_eq!(refusal("run --auth card hello").contains("chatgpt"), cfg!(feature = "chatgpt"));
    }

    #[test]
    fn options_may_surround_the_prompt() {
        let expected = Command::Run {
            options: Options {
                persist: true,
                requests: Some(3),
                time: Some(Duration::from_secs(900)),
                ..Options::default()
            },
            prompt: Prompt::Given("hello".into()),
        };
        assert_eq!(parsed("run --persist --time 15m --max-requests 3 hello").as_ref(), Ok(&expected));
        assert_eq!(parsed("run hello --time=15m --max-requests=3 --persist").as_ref(), Ok(&expected));
    }

    #[test]
    fn a_prompt_can_look_like_an_option() {
        let prompt = |line| match parsed(line) {
            Ok(Command::Run { prompt, .. }) => prompt,
            other => panic!("{other:?}"),
        };
        assert_eq!(prompt("run -- --persist"), Prompt::Given("--persist".into()));
        assert_eq!(prompt("run -- -"), Prompt::Given("-".into()));
        assert_eq!(prompt("run -"), Prompt::Piped);
        assert_eq!(prompt("run /quit"), Prompt::Given("/quit".into()));
        assert!(parsed("run --persist=yes hello").is_err());
    }

    #[test]
    fn durations_have_a_unit_and_a_ceiling() {
        for (text, seconds) in [("1s", Some(1)), ("15m", Some(900)), ("24h", Some(86_400))] {
            assert_eq!(duration(text), seconds.map(Duration::from_secs), "{text}");
        }
        for text in ["", "m", "15", "0s", "25h", "1.5h", "-1m", "15 m", "99999999999999999999h", "1é"] {
            assert_eq!(duration(text), None, "{text}");
        }
    }

    #[test]
    fn a_byte_order_mark_is_not_part_of_the_prompt() {
        assert_eq!(read_prompt("\u{feff}hé\r\n".as_bytes()), Ok("hé\r\n".into()));
        assert!(read_prompt("\u{feff}\r\n".as_bytes()).is_err());
        assert!(read_prompt(io::repeat(b'a')).is_err());
    }
}
