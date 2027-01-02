//! The executable's entry point: reads the arguments and starts exactly what they ask for.

use std::ffi::OsString;
use std::io::{self, BufReader, IsTerminal, Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crate::anthropic::is_workspace;
use crate::attempt::AttemptFile;
use crate::chat;
use crate::compute::{Compute, Requirement};
#[cfg(feature = "demo")]
use crate::connect::Pick;
use crate::connect::{self, Accounts, Auth, Connection, Payer, Services, Wish};
use crate::engine::{Failure, Limits, Mode};
use crate::helper::Connect;
use crate::history;
use crate::http::{has_key, is_harmless};
use crate::key;
use crate::once::{self, Once, note};
use crate::price;
use crate::provider::{EFFORTS, Vendor};
use crate::records;
use crate::report::{Log, Plan, Report};
use crate::screen::{self, Place};
use crate::settings::{self, Choice, Preset, duration};
use crate::shelf;
use crate::stdio::{self, Host};
use crate::store::{self, Store};
use crate::tools;
use crate::web::Web;

#[cfg(feature = "chatgpt")]
const PAYERS: &str = "  --auth chatgpt|api-key      Choose who pays, among what is already set up\n";
/// There is nothing to choose.
#[cfg(not(feature = "chatgpt"))]
const PAYERS: &str = "";
#[cfg(feature = "chatgpt")]
const PLANS: &str = "  --allow-chatgpt NAME        Let its users sign in with ChatGPT for this host
                              program, which they see under this name. Without
                              it, no ChatGPT plan pays for anything here
";
#[cfg(not(feature = "chatgpt"))]
const PLANS: &str = "";
const NO_REPORT: &str = "The report needs a new file in a folder that exists, so nothing was sent.";
const NO_PLACE: &str = "There is no place for settings. Set LEMMA_HOME to a full path.";
/// Larger than any prompt a model accepts.
const PROMPT_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, PartialEq)]
enum Command {
    Help,
    Version,
    /// Goes on with the saved conversation that has this ID, or begins a new one.
    Chat {
        demo: bool,
        id: Option<String>,
        /// Say what each question has used, in a new file.
        report: Option<PathBuf>,
        /// The folder to work in, unless it is the one in which Lemma was started.
        place: Option<PathBuf>,
    },
    /// Shows one saved conversation, or lists the latest or all of them.
    History {
        demo: bool,
        id: Option<String>,
        all: bool,
    },
    Delete {
        demo: bool,
        id: String,
        insist: bool,
    },
    Run {
        options: Options,
        prompt: Prompt,
    },
    Serve {
        demo: bool,
        profile: Option<String>,
        vendor: Option<Vendor>,
        /// What the host program is called, if its users may pay with their ChatGPT plans.
        plans: Option<String>,
    },
    /// The key of a host program.
    Key {
        profile: String,
        vendor: Vendor,
        act: key::Act,
    },
    Packages(shelf::Act),
    Tools(tools::Act),
    Records(records::Act),
}

#[derive(Debug, Default, PartialEq)]
struct Options {
    demo: bool,
    wish: Wish,
    mode: Mode,
    requests: Option<u32>,
    time: Option<Duration>,
    /// See [`price::amount`].
    cost: Option<i64>,
    /// Somebody wants no limit in dollars, whatever is usual.
    is_uncapped: bool,
    /// Another model or effort for this run only.
    model: Option<String>,
    effort: Option<&'static str>,
    /// Say what the run has used, to a person or in a new file.
    usage: bool,
    report: Option<PathBuf>,
    /// Where work goes that is no answer.
    attempt: Option<PathBuf>,
    /// How far the model may look around in public. Only for whoever says so, because a prompt can be anything.
    web: Web,
    /// The model may run programs. Only for whoever says so, for the same reason and because nobody is there to ask.
    compute: bool,
    /// It may use Lean for that as well.
    lean: bool,
    /// Others may help the model. Only for whoever says so, because that takes more requests.
    delegation: bool,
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
        Command::Chat { place: Some(_), .. } if !io::stdin().is_terminal() => {
            note("--cd is for a conversation in a terminal. One prompt alone gets no files.");
            2
        }
        Command::Chat { demo, id: None, report, .. } if !io::stdin().is_terminal() => {
            answer(&Options { demo, report, ..Options::default() }, Prompt::Piped, services)
        }
        Command::Chat { place: Some(place), .. } if !place.is_dir() => {
            note(&format!("There is no folder {}.", screen::escape(&place.display().to_string())));
            2
        }
        Command::Chat { demo, id, report, place } => with(services, |services| {
            let Ok(log) = report.as_deref().map(Log::new).transpose() else {
                note(NO_REPORT);
                return 2;
            };
            #[cfg(feature = "demo")]
            if demo {
                return chat::run(Some(connect::demo()), services.home, None, id.as_deref(), log, None);
            }
            let _ = demo;
            let services = shared(services);
            let status = chat::run(None, services.home.clone(), Some(services.clone()), id.as_deref(), log, place);
            settle(&services);
            status
        }),
        Command::History { demo, id: Some(id), .. } => with(services, |services| history::show(&services, demo, &id)),
        Command::History { demo, id: None, all } => with(services, |services| history::list(&services, demo, all)),
        Command::Delete { demo, id, insist } => {
            with(services, |services| history::delete(&services, demo, &id, insist))
        }
        Command::Run { options, prompt } => answer(&options, prompt, services),
        Command::Serve { demo, profile, vendor, plans } => serve((demo, profile, vendor, plans), services),
        Command::Key { profile, vendor, act } => with(services, |services| key::run(&services, &profile, vendor, act)),
        Command::Packages(act) => with(services, |services| shelf::run(&services, &act)),
        Command::Tools(act) => with(services, |services| tools::run(&services, &act)),
        Command::Records(act) => with(services, |services| records::run(&services, &act)),
    }
}

fn with(services: fn() -> io::Result<Services>, run: impl FnOnce(Services) -> i32) -> i32 {
    match services() {
        Ok(services) => run(services),
        Err(_) => {
            note(NO_PLACE);
            2
        }
    }
}

fn help() -> String {
    let Limits { requests, time, cost } = Preset::default().limits();
    let (minutes, dollars) = (time.unwrap_or_default().as_secs() / 60, price::dollars(cost.unwrap_or_default(), false));
    let requests = requests.unwrap_or_default();
    format!(
        "\
Lemma, a command-line agent for research conversations.

Usage:
  lemma [--cd FOLDER]         Start a conversation about this folder or another
                              one. It asks before the model may work there
  lemma history [--all]       List the saved conversations, the latest first
  lemma history ID            Print a saved conversation
  lemma resume ID [--cd FOLDER]
                              Open a saved conversation where it was, or in
                              another folder. This sends nothing
  lemma delete ID [--anyway]  Delete a saved conversation, even with open work
                              or with files that its programs have left
  lemma run [OPTIONS] PROMPT  Answer one prompt and exit, without saving it
  lemma run [OPTIONS] -       Read the whole prompt from standard input
  lemma serve --stdio         Serve a host program over standard streams
  lemma key set|status|remove Keep the API key of a host program
  lemma packages              Show the public Python packages that are here
  lemma packages add NAME...  Get some now, for programs without a network
  lemma packages remove NAME...|--all
                              Remove these and what was chosen with them
  lemma tools                 Show what else programs use, such as a compiler
                              or the public C++ libraries that are here
  lemma tools add NAME...     Get it now, for programs without a network
  lemma tools add mathlib MODULE...
                              Get only these modules of Mathlib and what they
                              need. Lean and Mathlib come in no other way
  lemma tools remove NAME|--all
  lemma artifacts [ID|--all]  Show what programs left and what was checked,
                              or where one of these comes from
  lemma artifacts add FILE    Keep a copy, so that programs can read it
  lemma artifacts remove ID [--anyway]
                              Remove a file or a record, even if a check
                              needs it
  lemma verify ID             Check the same again, or whether a file is still
                              what was kept. This asks no model
  lemma verify CHECKER ID ID  Have a checker of Lemma look at two files. There
                              are coloring, assignment, refutation and
                              coloring_encoding
  lemma export ID [FOLDER]    Write one of these, or all of a conversation, to
                              a new folder, with everything that it comes from

Options for a conversation:
  --report FILE               Write what each question has used to a new file,
                              one line of JSON for each

Options for run:
  --provider NAME             Use openai or anthropic, if it is already set up.
                              A key is for openai unless this says otherwise
{PAYERS}  --persist                   Keep working until the question is settled, for
                              up to {minutes} minutes, {requests} requests and {dollars} with a
                              key, or what /limits has set instead
  --native-persist            Not in this version: let OpenAI itself keep
                              GPT-6.3 Astra at the question
  --model ID                  Use this model for this run only
  --effort LEVEL              Let it think low, medium, high, xhigh or max
  --web live|cached|off       Let the model search the public web, or only what
                              its provider keeps of it. Off unless you say so
  --compute                   Let the model run Python and C++ programs, and
                              have a solver look at formulas, all of it
                              isolated from the network and your files. Lemma
                              gets what they need: packages from pypi.org, and
                              for C++ a compiler from github.com or
                              repo.msys2.org and libraries from there. Off
                              unless you say so. /compute in a conversation
                              sets how long one may run, and its memory
  --lean                      With --compute, let the model have proofs checked
                              with Lean, if `lemma tools add lean` has got it
  --delegation                An experiment: let the model have a helper, who
                              looks into a part, works the question out alone
                              or looks for errors. That is the same model, and
                              its requests count toward the same limits, which
                              are those of --persist
  --time 15m                  End the run after this long (s, m, h, up to 24h)
  --max-requests N            End the run after N model requests
  --max-cost 0.50             Send nothing that could cost more dollars in all.
                              Works with API keys and models of known price.
                              off drops the limit that --persist has with a key
  --usage                     Say what the run has used, on standard error
  --report FILE               Write that and more to a new JSON file, without
                              the prompt and the answer
  --attempt FILE              Keep the last finished attempt in a new file, or
                              unfinished work if there is none. It is empty if
                              there is an answer
  --                          Needed before a prompt that starts with a hyphen

Options for serve:
  --profile NAME              Use the API key saved for this host program
  --provider NAME             Use its key for openai or anthropic, else openai
{PLANS}
Options for key:
  --profile NAME              The host program that uses this key
  --provider NAME             Whose key it is, openai or anthropic
  --stdin                     Read the key from standard input. Without this,
                              you type it, and it stays invisible
  --workspace ID              Set where an Anthropic key pays, if it needs that

  -h, --help                  Show this help
  -V, --version               Show the version
"
    )
}

/// Panic messages can quote the text being handled, so only the location is reported.
pub fn quiet_panics() {
    std::panic::set_hook(Box::new(|panic| {
        let place = panic.location().map(|place| format!(" at {}:{}", place.file(), place.line()));
        let text = format!("internal error{}", place.unwrap_or_default());
        if !crate::live::takes_problem(&text) {
            note(&text);
        }
    }));
}

pub fn print(text: &str) -> i32 {
    let mut stdout = io::stdout().lock();
    i32::from(stdout.write_all(text.as_bytes()).and_then(|()| stdout.flush()).is_err())
}

fn answer(options: &Options, prompt: Prompt, services: fn() -> io::Result<Services>) -> i32 {
    crate::os::on_interrupt(None);
    let Ready { connection, choice, limits, services } = match connect(options, services) {
        Ok(ready) => ready,
        Err(message) => {
            note(&message);
            return 2;
        }
    };
    let model = choice.as_ref().map(|choice| choice.model.clone());
    let another = match options.delegation.then(|| again(&connection, choice, services.clone())).transpose() {
        Ok(another) => another,
        Err(why) => {
            note(why);
            return 2;
        }
    };
    let compute = match options.compute.then(|| computing(&connection, services.as_deref())).transpose() {
        Ok(compute) => compute,
        Err(why) => {
            note(why);
            return 2;
        }
    };
    if let Some(compute) = compute.as_ref().filter(|_| options.lean) {
        compute.use_lean(true);
        compute.missing_lean().iter().flat_map(|notice| notice.lines()).for_each(note);
    }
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
    let plan =
        Plan { auth: connection.auth, model, effort: connection.effort, mode: options.mode, limits, web: options.web };
    let path = options.attempt.as_deref();
    let Ok(attempt) = path.map(AttemptFile::new).transpose() else {
        note("The attempt needs a new file that can be replaced, in a folder that exists, so nothing was sent.");
        return 2;
    };
    let path = options.report.as_deref();
    let report = match (options.usage || path.is_some()).then(|| Report::new(plan, path, options.usage)).transpose() {
        Ok(report) => report,
        Err(_) => {
            if let Some(attempt) = attempt {
                attempt.take_back();
            }
            note(NO_REPORT);
            return 2;
        }
    };
    if let Some(auth) = connection.auth {
        let answers = connection.answers(options.mode).join(" · ");
        note(&screen::Look::Plain.own(&format!("{answers} · {}", auth.billing()[0])));
    }
    let (web, mode) = (options.web, options.mode);
    let once = Once {
        prompt,
        mode,
        limits,
        counts: options.demo,
        report,
        web,
        attempt,
        compute: compute.map(Arc::new),
        connect: another,
    };
    let status = once::run(once, connection);
    if let Some(services) = services {
        settle(&services);
    }
    status
}

/// Makes further connections just like this one, with the same payer, for those who help its model.
fn again(
    connection: &Connection,
    choice: Option<Choice>,
    services: Option<Arc<Services>>,
) -> Result<Connect, &'static str> {
    if !connection.traits.tools {
        return Err("Nobody has said that this model can use tools, so nobody could help it. Nothing was sent.");
    }
    let known = connection.payer.clone().zip(choice).zip(services).filter(|_| connection.party.is_some());
    let Some(((payer, choice), services)) = known else {
        return Err(
            "Lemma cannot tell this account or key from another one, so nobody can help here. Nothing was sent.",
        );
    };
    Ok(Arc::new(move || {
        payer.check().ok()?;
        Some(connect::connect(&services, payer.clone(), &choice))
    }))
}

/// What the model needs to run programs. Nobody gets less than they have asked for without knowing.
#[cfg(windows)]
fn computing(connection: &Connection, services: Option<&Services>) -> Result<Compute, &'static str> {
    use crate::compute;
    use crate::workspace::Permission;
    let Some((services, install)) = services.and_then(|services| Some((services, services.compute.clone()?))) else {
        return Err("This Lemma cannot run programs, so nothing was sent.");
    };
    if !connection.traits.tools {
        return Err("Nobody has said that this model can use tools, so it could not run programs. Nothing was sent.");
    }
    let compute = Compute::new(install, &services.home, Permission::Auto).unattended();
    compute.set_ceiling(crate::settings::load(&services.home).compute.unwrap_or_default());
    match compute.trouble() {
        Some(code) => Err(compute::unavailable(code)),
        None => Ok(compute),
    }
}

#[cfg(not(windows))]
fn computing(_: &Connection, _: Option<&Services>) -> Result<Compute, &'static str> {
    Err("This Lemma cannot run programs, so nothing was sent.")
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

/// Everything that a run needs besides its prompt.
struct Ready {
    connection: Connection,
    /// The model that is asked, and how. The demo has none.
    choice: Option<Choice>,
    limits: Limits,
    /// They have to outlive the connection.
    services: Option<Arc<Services>>,
}

/// The connection that was chosen before, with the model and the effort that this run is to have.
fn connect(options: &Options, services: fn() -> io::Result<Services>) -> Result<Ready, String> {
    let limits = |preset: Preset| {
        let is_plain = options.mode == Mode::Usual && !options.delegation;
        let usual = if is_plain { Limits::standard(false) } else { preset.limits() };
        Limits {
            requests: options.requests.or(usual.requests),
            time: options.time.or(usual.time),
            cost: options.cost.or(usual.cost).filter(|_| !options.is_uncapped),
        }
    };
    #[cfg(feature = "demo")]
    if options.demo {
        let limits = Limits { cost: None, ..limits(Preset::default()) };
        return Ok(Ready { connection: connect::demo(), choice: None, limits, services: None });
    }
    let services = shared(services().map_err(|_| NO_PLACE)?);
    if options.mode == Mode::Native && !services.native {
        return Err(screen::failure("native_unavailable", None, None, Place::Shell));
    }
    let explain =
        |vendor, failure: Failure| screen::failure(&failure.code, failure.detail.as_deref(), vendor, Place::Shell);
    let (auth, choice) =
        connect::chosen(&services, options.wish).map_err(|failure| explain(options.wish.vendor, failure))?;
    let vendor = Some(auth.vendor());
    let choice = choice.with(auth.vendor(), options.model.as_deref(), options.effort);
    let mut payer =
        Payer::open(&services, auth, choice.account.as_deref()).map_err(|failure| explain(vendor, failure))?;
    if options.delegation {
        // Everybody who helps has to be able to tell that they have the same payer.
        payer.identify().map_err(|failure| explain(vendor, failure))?;
    }
    let connection = connect::connect(&services, payer, &choice);
    let refused = |code| Err::<(), _>(screen::failure(code, None, vendor, Place::Shell));
    if connection.rejected_effort.is_some() && options.mode != Mode::Native {
        // Only whoever has named a model and no effort can have meant something else than what was saved.
        if options.model.is_none() || options.effort.is_some() {
            refused("effort_unsupported")?;
        }
        let model = &connection.name;
        note(&format!(
            "The effort that you usually use is not known to be available for {model}, so the model decides."
        ));
    }
    let mut limits = limits(settings::load(&services.home).persist);
    if let Err(code) = connection.supports(options.mode, &limits) {
        if options.cost.is_some() || options.mode == Mode::Native || code == "persist_unsupported" {
            refused(code)?;
        }
        // Everybody knows that about a plan, but not about a model or about old prices.
        if code != "cost_of_plan" {
            once::note(screen::no_dollars(code));
        }
        limits.cost = None;
    }
    connection.searches(options.web, options.mode, &limits).or_else(refused)?;
    Ok(Ready { connection, choice: Some(choice), limits, services: Some(services) })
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

type Serving = (bool, Option<String>, Option<Vendor>, Option<String>);

fn serve((demo, profile, vendor, plans): Serving, services: fn() -> io::Result<Services>) -> i32 {
    // Nothing is looked for before a host needs it.
    static OPENED: OnceLock<Option<Services>> = OnceLock::new();
    static PAYING: OnceLock<Arc<Accounts>> = OnceLock::new();
    let services = move || OPENED.get_or_init(|| services().ok()).as_ref();
    let provider = vendor.map(|vendor| vendor.facts().word);
    let vendor = vendor.unwrap_or(Vendor::OpenAi);
    // No profile has this name, because each begins with `host-`.
    let scope = if demo { Some("demo-host".to_owned()) } else { profile.as_ref().map(|name| format!("host-{name}")) };
    let place = scope.clone();
    let accounts = Arc::new(Accounts::new(Box::new(services), profile, vendor, plans));
    let (opening, paying) = (accounts.clone(), accounts.clone());
    let accounts = PAYING.get_or_init(|| accounts).clone();
    let host = Host {
        demo,
        auth_methods: if demo { &[] } else { accounts.methods() },
        provider,
        vendor: (!demo).then_some(vendor),
        executes: Box::new(move || services().is_some_and(|services| services.executes)),
        open: Box::new(move |pick| {
            #[cfg(feature = "demo")]
            if demo {
                return match pick {
                    Pick { auth: Some(_), .. } => Err("auth_not_allowed"),
                    Pick { model: Some(model), .. } if *model != "demo" => Err("model_unsupported"),
                    Pick { effort: Some(_), .. } => Err("effort_unsupported"),
                    _ => Ok(connect::demo()),
                };
            }
            opening.open(pick)
        }),
        party: Box::new(move |auth| {
            #[cfg(feature = "demo")]
            if demo {
                return connect::demo().party.ok_or("internal");
            }
            paying.party(auth)
        }),
        store: Box::new(move || {
            // Without a profile there is no key either, so there is nobody whose conversations these would be.
            let scope = scope.as_deref().ok_or("api_key_required")?;
            let home = &services().ok_or("history_unavailable")?.home;
            Store::open(home, scope, store::wall())
        }),
        place: Box::new(move || {
            let (scope, services) = (place.clone()?, services()?);
            Some(stdio::Place { home: services.home.clone(), scope, install: services.compute.clone() })
        }),
        accounts: (!demo).then_some(accounts),
        clock: Arc::new(Instant::now),
        give_up: || {
            PAYING.get().into_iter().for_each(|accounts| accounts.settle());
            std::process::exit(1)
        },
    };
    let status = stdio::serve(BufReader::new(io::stdin()), io::stdout(), host);
    PAYING.get().into_iter().for_each(|accounts| accounts.settle());
    status
}

/// What a host program is called. Its users see that where they sign in, so it has to be its own name.
fn program_name(name: Option<String>) -> Result<String, String> {
    if !cfg!(feature = "chatgpt") {
        return Err("This Lemma was built without ChatGPT.".into());
    }
    let is_name = |name: &String| (1..=64).contains(&name.chars().count()) && !name.chars().any(char::is_control);
    let name = name.map(|name| name.trim().to_owned()).filter(is_name);
    name.ok_or_else(|| "`--allow-chatgpt` needs the name of your program, with at most 64 characters.".into())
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
            let (mut stdio, mut demo, mut profile, mut vendor, mut plans) = (false, false, None, None, None);
            while let Some(argument) = arguments.next() {
                match argument.split_once('=').map_or((argument.as_str(), None), |(name, value)| (name, Some(value))) {
                    ("-h" | "--help", None) => return Ok(Command::Help),
                    ("--stdio", None) => stdio = true,
                    ("--demo", None) => demo = has_demo()?,
                    ("--profile", value) => {
                        profile = Some(profile_name(value.map(str::to_owned).or_else(|| arguments.next()))?);
                    }
                    ("--provider", value) => {
                        vendor = Some(provider(value.map(str::to_owned).or_else(|| arguments.next()))?);
                    }
                    ("--allow-chatgpt", value) => {
                        plans = Some(program_name(value.map(str::to_owned).or_else(|| arguments.next()))?);
                    }
                    _ => return Err(unexpected(&argument)),
                }
            }
            match profile {
                _ if !stdio => Err("`lemma serve` needs --stdio.".into()),
                Some(_) if demo => Err("The demo needs no key, so it takes no --profile.".into()),
                _ if demo && vendor.is_some() => Err("The demo has no provider, so it takes no --provider.".into()),
                None if plans.is_some() => Err("`--allow-chatgpt` needs --profile.".into()),
                _ if plans.is_some() && vendor.is_some_and(|vendor| vendor != Vendor::OpenAi) => {
                    Err("`--allow-chatgpt` only goes with the provider openai.".into())
                }
                profile => Ok(Command::Serve { demo, profile, vendor, plans }),
            }
        }
        Some("key") => {
            arguments.next();
            parse_key(arguments)
        }
        Some("packages") => {
            arguments.next();
            parse_packages(arguments)
        }
        Some("tools") => {
            arguments.next();
            parse_tools(arguments.collect())
        }
        Some("artifacts" | "verify" | "export") => {
            let command = arguments.next().unwrap_or_default();
            parse_records(&command, arguments.collect())
        }
        Some("history" | "resume" | "delete") => {
            let command = arguments.next().unwrap_or_default();
            let (mut demo, mut all, mut insist, mut id, mut report) = (false, false, false, None, None);
            let mut place = None;
            while let Some(argument) = arguments.next() {
                match (argument.as_str(), &*command) {
                    ("-h" | "--help", _) => return Ok(Command::Help),
                    (name, "resume") if is_report(name) => report = Some(new_file(name, &mut arguments)?),
                    (name, "resume") if is_place(name) => place = Some(folder(name, &mut arguments)?),
                    ("--demo", _) => demo = has_demo()?,
                    ("--all", "history") => all = true,
                    ("--anyway", "delete") => insist = true,
                    // It can only be a name that Lemma has given.
                    _ if id.is_none() && connect::is_profile(&argument) && !argument.starts_with('-') => {
                        id = Some(argument);
                    }
                    _ => return Err(unexpected(&argument)),
                }
            }
            match (&*command, id) {
                ("history", Some(_)) if all => Err("`lemma history` takes an ID or --all, not both.".into()),
                ("history", id) => Ok(Command::History { demo, id, all }),
                (_, None) => Err(format!("`lemma {command}` needs an ID. `lemma history` lists them.")),
                ("resume", id) => Ok(Command::Chat { demo, id, report, place }),
                (_, Some(id)) => Ok(Command::Delete { demo, id, insist }),
            }
        }
        _ => {
            let (mut demo, mut report, mut place) = (false, None, None);
            while let Some(argument) = arguments.next() {
                match argument.as_str() {
                    "-h" | "--help" => return Ok(Command::Help),
                    "-V" | "--version" => return Ok(Command::Version),
                    name if is_report(name) => report = Some(new_file(name, &mut arguments)?),
                    name if is_place(name) => place = Some(folder(name, &mut arguments)?),
                    "--demo" => demo = has_demo()?,
                    _ => return Err(unexpected(&argument)),
                }
            }
            if demo && place.is_some() {
                return Err("The demo works with no files, so it takes no --cd.".into());
            }
            Ok(Command::Chat { demo, id: None, report, place })
        }
    }
}

fn is_place(name: &str) -> bool {
    name == "--cd" || name.starts_with("--cd=")
}

/// The folder that such an option names.
fn folder(name: &str, arguments: &mut impl Iterator<Item = String>) -> Result<PathBuf, String> {
    let next = || arguments.next().filter(|path| !path.starts_with("-"));
    let value = name.split_once("=").map(|(_, value)| value.to_owned()).or_else(next);
    // Windows takes \" for a quote, also in "C:\My Work\", and no name there can have one.
    let value = value.map(|value| value.strip_suffix('"').map(|value| format!("{value}\\")).unwrap_or(value));
    value.filter(|value| !value.is_empty()).map(PathBuf::from).ok_or_else(|| "--cd needs the path of a folder.".into())
}

fn parse_packages(mut arguments: impl Iterator<Item = String>) -> Result<Command, String> {
    const WHAT: &str = "`lemma packages` takes add or remove, and names such as numpy or scipy==1.18.1.";
    let act = arguments.next();
    let words: Vec<String> = arguments.collect();
    if act.iter().chain(&words).any(|word| matches!(&**word, "-h" | "--help")) {
        return Ok(Command::Help);
    }
    let names = Requirement::read_all(&words).filter(|names| !names.is_empty());
    Ok(Command::Packages(match (act.as_deref(), names) {
        (None, _) => shelf::Act::Show,
        (Some("add"), Some(names)) => shelf::Act::Add(names),
        (Some("remove"), None) if words == ["--all"] => shelf::Act::Remove(None),
        (Some("remove"), Some(names)) if names.iter().all(Requirement::is_any) => shelf::Act::Remove(Some(names)),
        _ => return Err(WHAT.into()),
    }))
}

fn parse_tools(words: Vec<String>) -> Result<Command, String> {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    // A library can have a version here, as in `eigen3>=3.4`.
    let is_plain = |name: &str, more: &str| {
        !name.starts_with(['-', '.']) && name.chars().all(|part| part.is_ascii_alphanumeric() || more.contains(part))
    };
    let is_name = |name: &str| is_plain(name, "._+-/");
    Ok(Command::Tools(match *words {
        ["-h" | "--help", ..] | [_, "-h" | "--help"] => return Ok(Command::Help),
        [] => tools::Act::Show,
        ["add", ref names @ ..] if !names.is_empty() && names.iter().all(|name| is_plain(name, "._+-<>=~!,*/@")) => {
            tools::Act::Add(names.iter().map(|name| (*name).to_owned()).collect())
        }
        ["remove", "--all"] => tools::Act::Remove(None),
        ["remove", name] if is_name(name) => tools::Act::Remove(Some(name.into())),
        _ => return Err("`lemma tools` takes add or remove and a name. Alone it shows them.".into()),
    }))
}

fn parse_records(command: &str, words: Vec<String>) -> Result<Command, String> {
    if words.iter().any(|word| matches!(&**word, "-h" | "--help")) {
        return Ok(Command::Help);
    }
    // It can only be a name that Lemma has given. A path can be anything.
    let is_name = |word: &str| connect::is_profile(word) && !word.starts_with('-');
    let is_checker = |word: &str| is_name(&word.replace('_', "-"));
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    Ok(Command::Records(match (command, &*words) {
        ("artifacts", []) => records::Act::Show { id: None, all: false },
        ("artifacts", ["--all"]) => records::Act::Show { id: None, all: true },
        ("artifacts", ["add", file]) if !file.starts_with('-') => records::Act::Add(file.into()),
        ("artifacts", ["remove", id]) if is_name(id) => records::Act::Remove { id: (*id).into(), insist: false },
        ("artifacts", ["remove", id, "--anyway"] | ["remove", "--anyway", id]) if is_name(id) => {
            records::Act::Remove { id: (*id).into(), insist: true }
        }
        ("artifacts", [id]) if is_name(id) && !["add", "remove"].contains(id) => {
            records::Act::Show { id: Some((*id).into()), all: false }
        }
        ("verify", [id]) if is_name(id) => records::Act::Verify((*id).into()),
        ("verify", [checker, one, other]) if is_checker(checker) && is_name(one) && is_name(other) => {
            records::Act::Check { checker: (*checker).into(), ids: [(*one).into(), (*other).into()] }
        }
        ("export", [id]) if is_name(id) => records::Act::Export { id: (*id).into(), to: None },
        ("export", [id, to]) if is_name(id) && !to.starts_with('-') => {
            records::Act::Export { id: (*id).into(), to: Some(to.into()) }
        }
        ("artifacts", _) => return Err("`lemma artifacts` takes an ID, --all, add FILE or remove ID.".into()),
        ("verify", _) => {
            return Err("`lemma verify` takes the ID of a check or a file, or a checker and two files.".into());
        }
        _ => return Err("`lemma export` takes an ID and the name of a new folder.".into()),
    }))
}

fn parse_key(mut arguments: impl Iterator<Item = String>) -> Result<Command, String> {
    const WHAT: &str = "`lemma key` takes set, status or remove.";
    let act = arguments.next().ok_or(WHAT)?;
    if matches!(&*act, "-h" | "--help") {
        return Ok(Command::Help);
    }
    let (mut profile, mut vendor, mut is_piped, mut workspace) = (None, None, false, None);
    while let Some(argument) = arguments.next() {
        let (name, attached) = argument.split_once('=').map_or((&*argument, None), |(name, value)| (name, Some(value)));
        let mut value = || attached.map(str::to_owned).or_else(|| arguments.next());
        match name {
            "-h" | "--help" => return Ok(Command::Help),
            "--profile" => {
                // Nobody has saved anything under such a name yet, and it can be a key in the wrong place.
                let name = value().filter(|name| !has_key(name));
                profile = Some(profile_name(name)?);
            }
            "--provider" => vendor = Some(provider(value())?),
            "--stdin" if attached.is_none() && act == "set" => is_piped = true,
            "--workspace" if act == "set" => {
                let id = value().filter(|id| is_workspace(id));
                workspace = Some(id.ok_or("--workspace takes the ID of a workspace of Anthropic.")?);
            }
            // It can be a key in the wrong place, so nobody repeats it.
            _ => return Err("`lemma key` does not know one of these arguments. A key is never one.".into()),
        }
    }
    let act = match &*act {
        "set" => key::Act::Set { is_piped, workspace },
        "status" => key::Act::Status,
        "remove" => key::Act::Remove,
        _ => return Err(WHAT.into()),
    };
    let profile = profile.ok_or("`lemma key` needs the --profile of a host program.")?;
    let vendor = vendor.ok_or("`lemma key` needs --provider openai or --provider anthropic.")?;
    if vendor != Vendor::Anthropic && matches!(act, key::Act::Set { workspace: Some(_), .. }) {
        return Err("Only a key of Anthropic can have a --workspace.".into());
    }
    Ok(Command::Key { profile, vendor, act })
}

fn profile_name(name: Option<String>) -> Result<String, String> {
    let name = name.filter(|name| connect::is_profile(name));
    name.ok_or_else(|| "--profile takes a name of up to 64 lowercase letters, digits and hyphens.".into())
}

fn is_report(argument: &str) -> bool {
    argument.split_once('=').map_or(argument, |(name, _)| name) == "--report"
}

/// The file that an option names, either in the same argument or in the next one.
fn new_file(argument: &str, arguments: &mut impl Iterator<Item = String>) -> Result<PathBuf, String> {
    let (name, attached) = argument.split_once('=').map_or((argument, None), |(name, value)| (name, Some(value)));
    // Whoever has forgotten a value has not named a file after the next option.
    let next = || arguments.next().filter(|path| !path.starts_with('-'));
    let path = attached.map(str::to_owned).or_else(next).filter(|path| !path.is_empty());
    Ok(path.ok_or(format!("{name} takes the name of a new file."))?.into())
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
        // Whoever has forgotten a value has not named a file after the next option.
        let is_option = |value: &str| attached.is_none() && value.starts_with('-');
        // What is wrong is not repeated, because it can be a key in the wrong place.
        let mut value = || attached.clone().or_else(|| arguments.next()).ok_or(format!("{name} needs a value."));
        match name {
            "--time" => {
                options.time = Some(duration(&value()?).ok_or("--time takes a length such as 15m, up to 24h.")?);
            }
            "--max-requests" => {
                let requests = value()?.parse().ok().filter(|requests| *requests > 0);
                options.requests = Some(requests.ok_or("--max-requests takes a number above 0.")?);
            }
            "--provider" => options.wish.vendor = Some(provider(Some(value()?))?),
            "--auth" => {
                options.wish.auth = Some(match value()?.as_str() {
                    "api-key" => "api_key",
                    #[cfg(feature = "chatgpt")]
                    "chatgpt" => "chatgpt",
                    #[cfg(feature = "chatgpt")]
                    _ => return Err("--auth takes chatgpt or api-key.".into()),
                    #[cfg(not(feature = "chatgpt"))]
                    _ => return Err("This build uses API keys only.".into()),
                });
            }
            "--max-cost" => {
                let value = value()?;
                options.is_uncapped = value == "off";
                let help = "--max-cost takes an amount of dollars such as 0.50, or off.";
                let amount = || price::amount(&value).ok_or(help);
                options.cost = if options.is_uncapped { None } else { Some(amount()?) };
            }
            "--model" => {
                let model = value()?;
                if has_key(&model) {
                    return Err("That looks like an API key, not like a model.".into());
                }
                if !is_harmless(&model) || is_option(&model) {
                    return Err("--model takes the ID of a model, such as gpt-6.2-sol.".into());
                }
                options.model = Some(model);
            }
            "--effort" => {
                let value = value()?;
                let known = EFFORTS.iter().find(|(effort, _)| *effort == value).map(|(effort, _)| *effort);
                options.effort = Some(known.ok_or("--effort takes low, medium, high, xhigh or max.")?);
            }
            "--web" => {
                options.web = Web::named(&value()?).ok_or("--web takes live, cached or off.")?;
            }
            "--report" => options.report = Some(new_file(&argument, &mut arguments)?),
            "--attempt" => options.attempt = Some(new_file(&argument, &mut arguments)?),
            _ if attached.is_some() => return Err(unexpected(&argument)),
            "--" => literal = true,
            "--usage" => options.usage = true,
            "--compute" => options.compute = true,
            "--lean" => options.lean = true,
            "--delegation" => options.delegation = true,
            "--demo" => options.demo = has_demo()?,
            "--persist" | "--native-persist" => {
                let mode = if name == "--persist" { Mode::Persist } else { Mode::Native };
                if ![Mode::Usual, mode].contains(&options.mode) {
                    return Err("A run takes --native-persist and --persist only one at a time.".into());
                }
                options.mode = mode;
            }
            "-h" | "--help" => return Ok(Command::Help),
            _ => return Err(unexpected(&argument)),
        }
    }
    if options.delegation && (options.demo || options.mode == Mode::Native) {
        return Err("--delegation works neither with the demo nor with --native-persist.".into());
    }
    if options.lean && !options.compute {
        return Err("--lean works together with --compute, because Lean runs what is in a proof.".into());
    }
    // This meant the key for OpenAI before there was any other, so scripts that say it keep their payer.
    if options.wish.auth == Some("api_key") {
        options.wish.vendor.get_or_insert(Vendor::OpenAi);
    }
    let Wish { vendor, auth } = options.wish;
    // What no connection can be is refused before anything is looked up.
    if let (Some(vendor), Some(word)) = (vendor, auth)
        && !Auth::ALL.iter().any(|auth| (auth.vendor(), auth.word()) == (vendor, word))
    {
        return Err(format!("A ChatGPT plan does not pay for {}. Use --auth api-key.", vendor.facts().name));
    }
    match prompt {
        Some(_) if options.mode == Mode::Native && options.demo => {
            Err("The demo is scripted, so it takes no --native-persist.".into())
        }
        Some(_) if options.mode == Mode::Native && options.effort.is_some() => {
            Err("OpenAI manages the effort with --native-persist, so that takes no --effort.".into())
        }
        Some(_) if options.demo && auth.is_some() => Err("The demo is free, so it takes no --auth.".into()),
        Some(_) if options.demo && vendor.is_some() => {
            Err("The demo has no provider, so it takes no --provider.".into())
        }
        Some(_) if options.demo && (options.cost.is_some() || options.is_uncapped) => {
            Err("The demo is free, so it takes no --max-cost.".into())
        }
        Some(_) if options.demo && options.web.is_on() => {
            Err("The demo is scripted, so it does not search the web.".into())
        }
        Some(_) if options.demo && (options.model.is_some() || options.effort.is_some()) => {
            Err("The demo is scripted, so it takes no --model and no --effort.".into())
        }
        Some(_) if auth == Some("chatgpt") && options.cost.is_some() => {
            Err(screen::failure("cost_of_plan", None, None, Place::Menu))
        }
        Some(Prompt::Given(prompt)) if prompt.trim().is_empty() => Err("The prompt is empty.".into()),
        Some(prompt) => Ok(Command::Run { options, prompt }),
        None => Err("`lemma run` needs a prompt, or - to read it from standard input.".into()),
    }
}

fn provider(name: Option<String>) -> Result<Vendor, String> {
    name.as_deref().and_then(Vendor::named).ok_or_else(|| {
        let names: Vec<_> = Vendor::ALL.iter().map(|vendor| vendor.facts().word).collect();
        format!("--provider takes {}.", names.join(" or "))
    })
}

/// Repeats only what cannot be a key.
fn unexpected(argument: &str) -> String {
    let name = argument.split('=').next().unwrap_or_default();
    let is_word = name.len() <= 20 && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'-');
    let name = if is_word { format!(": {name}") } else { ".".into() };
    format!("Unknown command or option{name}")
}

fn has_demo() -> Result<bool, String> {
    if cfg!(feature = "demo") { Ok(true) } else { Err("This build has no demo. Build it with --features demo.".into()) }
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
        assert!(help.contains("15 minutes, 24 requests and $2.00") && help.contains("\n  --  "), "{help}");
        let refusal = |line| parsed(line).unwrap_err();
        assert!(refusal("run --time 25h hello").contains("up to 24h"));
        assert_eq!(refusal("run --auth card hello").contains("chatgpt"), cfg!(feature = "chatgpt"));
    }

    #[test]
    fn options_may_surround_the_prompt() {
        let expected = Command::Run {
            options: Options {
                mode: Mode::Persist,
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
    fn no_host_has_a_plan_unless_its_owner_starts_it_with_one() {
        let serve = |more: &str| parse(["serve", "--stdio"].into_iter().chain(more.split('|')).map(OsString::from));
        let plans = |more: &str| match serve(more) {
            Ok(Command::Serve { plans, .. }) => plans,
            other => panic!("{other:?}"),
        };
        assert_eq!(plans("--profile|studio"), None);
        let named = "--profile|studio|--allow-chatgpt|Synthetic Studio";
        if cfg!(feature = "chatgpt") {
            assert_eq!(plans(named).as_deref(), Some("Synthetic Studio"));
            assert_eq!(plans("--allow-chatgpt=Studio|--profile=studio|--provider=openai").as_deref(), Some("Studio"));
        } else {
            assert!(serve(named).unwrap_err().contains("built without ChatGPT"));
        }
        assert_eq!(help().contains("--allow-chatgpt"), cfg!(feature = "chatgpt"));
        let long = format!("--profile|studio|--allow-chatgpt|{}", "x".repeat(65));
        for wrong in [
            "--allow-chatgpt|Studio",
            "--profile|studio|--allow-chatgpt",
            "--profile|studio|--allow-chatgpt| ",
            "--profile|studio|--provider|anthropic|--allow-chatgpt|Studio",
            &long,
        ] {
            assert!(serve(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn lean_and_modules_of_mathlib_come_by_their_names() {
        let add =
            |names: &[&str]| Ok(Command::Tools(tools::Act::Add(names.iter().map(|name| (*name).to_owned()).collect())));
        assert_eq!(parsed("tools add lean gmp>=6.3 some/one@v1"), add(&["lean", "gmp>=6.3", "some/one@v1"]));
        assert_eq!(
            parsed("tools add mathlib Mathlib.Tactic.Ring Mathlib.Data.Real.Basic"),
            add(&["mathlib", "Mathlib.Tactic.Ring", "Mathlib.Data.Real.Basic"])
        );
        for line in
            ["tools add", "tools add mathlib --all", "tools remove mathlib Mathlib.Tactic.Ring", "tools get lean"]
        {
            assert!(parsed(line).is_err(), "{line}");
        }
        assert!(matches!(parsed("run --lean --compute hello"), Ok(Command::Run { options, .. }) if options.lean));
        assert!(parsed("run --lean hello").unwrap_err().contains("works together with --compute"));
    }

    #[test]
    fn a_limit_in_dollars_is_an_exact_amount() {
        let cost = |line| match parsed(line) {
            Ok(Command::Run { options, .. }) => options.cost,
            other => panic!("{other:?}"),
        };
        assert_eq!(cost("run --max-cost 0.50 hello"), Some(price::DOLLAR / 2));
        assert_eq!(cost("run hello --max-cost=$2 --persist"), Some(2 * price::DOLLAR));
        // The last one counts.
        for (line, expected) in
            [("--max-cost off", (None, true)), ("--max-cost off --max-cost 1", (Some(price::DOLLAR), false))]
        {
            let Ok(Command::Run { options, .. }) = parsed(&format!("run {line} hi")) else { panic!("{line}") };
            assert_eq!((options.cost, options.is_uncapped), expected);
        }
        for line in ["run --max-cost 0 hi", "run --max-cost -1 hi", "run --max-cost 1,50 hi", "run --max-cost=1e2 hi"] {
            assert!(parsed(line).unwrap_err().contains("such as 0.50"), "{line}");
        }
        if cfg!(feature = "chatgpt") {
            let refusal = parsed("run --auth chatgpt --max-cost 1 hello").unwrap_err();
            assert!(refusal.contains("no price for each request"), "{refusal}");
        }
        if cfg!(feature = "demo") {
            assert!(parsed("run --demo --max-cost 1 hello").unwrap_err().contains("The demo is free"));
        }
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
    fn a_byte_order_mark_is_not_part_of_the_prompt() {
        assert_eq!(read_prompt("\u{feff}hé\r\n".as_bytes()), Ok("hé\r\n".into()));
        assert!(read_prompt("\u{feff}\r\n".as_bytes()).is_err());
        assert!(read_prompt(io::repeat(b'a')).is_err());
    }
}
