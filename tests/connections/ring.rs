//! The same work with every connection: once for a ChatGPT plan, once for each key. The provider only decides how the
//! words travel. What is checked, when a run goes on and what it is worth is decided in one place for all of them.
//!
//! The children are hosts, because these say everything in a way that can be compared. They use the real adapters, and
//! this program adds the checker. No executable has one, or lets a host use a plan.

use std::io::Write;
use std::sync::atomic::AtomicU32;
use std::time::{Duration, Instant};

use lemma::connect::{self, Connection};
#[cfg(feature = "chatgpt")]
use lemma::connect::{Auth, Payer};
use lemma::engine::{Ask, Checked, Checker, Permit, Tool, Tools};
use lemma::provider::Vendor;
use lemma::stdio;
use lemma::store::{self, Store};
use support::dialect::{EVIDENCE, QUESTION, RING, Ring};
use support::fixture::{Gates, Held, hold};

use super::providers::{HOST_CLAUDE_KEY, NEW_CLAUDE_KEY};
use super::*;

pub const TESTS: &[(&str, fn())] = tests![
    the_same_work_ends_the_same_way_for_everybody,
    a_conversation_goes_on_with_what_was_said,
    an_answer_that_never_ends_well_leads_to_nothing,
    stop_wins_over_an_answer_that_is_almost_there,
    every_limit_holds_for_everybody,
    a_claim_is_no_evidence,
    a_refusal_ends_the_work,
    two_calls_get_two_results_in_order,
    strange_calls_get_answers_and_nothing_else,
    a_repeated_call_uses_what_is_known,
    what_a_request_has_used_counts_once,
    a_saved_check_is_not_repeated_after_a_crash,
    a_request_without_an_end_is_not_repeated_after_a_crash,
    a_question_can_wait_change_and_go_on,
    nothing_goes_on_alone_without_consent,
    a_hundred_questions_need_a_hundred_requests,
    a_long_answer_can_be_stopped_again_and_again,
    nothing_private_is_left_behind,
];

/// Who pays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    #[cfg(feature = "chatgpt")]
    Plan,
    Key(Vendor),
}

pub const EVERYBODY: &[Who] = &[
    #[cfg(feature = "chatgpt")]
    Who::Plan,
    Who::Key(Vendor::OpenAi),
    Who::Key(Vendor::Anthropic),
];

impl Who {
    pub fn dialect(self) -> Dialect {
        match self {
            Self::Key(Vendor::Anthropic) => Dialect::Messages,
            _ => Dialect::Responses,
        }
    }

    fn word(self) -> &'static str {
        match self {
            #[cfg(feature = "chatgpt")]
            Self::Plan => "plan",
            Self::Key(vendor) => vendor.facts().word,
        }
    }
}

static DONE: AtomicU32 = AtomicU32::new(0);
static LOOKS: AtomicU32 = AtomicU32::new(0);

/// Waits here if a test has asked for that.
fn gate(point: &str) {
    if std::env::var("HOLD").is_ok_and(|target| target == point) {
        hold(point);
    }
}

fn beside(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("LEMMA_HOME").unwrap()).join("..").join(name)
}

/// Writes down what has really happened, whatever anybody is told about it.
fn happened(what: &str) {
    let mut log = fs::OpenOptions::new().create(true).append(true).open(beside("effects")).unwrap();
    writeln!(log, "{what}").unwrap();
    DONE.fetch_add(1, Ordering::SeqCst);
    LOOKS.store(0, Ordering::SeqCst);
}

/// The ring, with every check written down.
struct Logged(Ring);

impl Checker for Logged {
    fn tool(&self) -> Tool {
        self.0.tool()
    }

    fn check(&self, arguments: &str) -> Checked {
        happened("check");
        self.0.check(arguments)
    }
}

/// Something that leaves a trace and can be undone: it sets a number in a file. There is no such thing outside of tests.
struct Lever;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Pull {
    target: String,
    revision: u32,
    value: i64,
}

pub const LEVER: &str = "set_lever";

/// The number of changes so far.
fn revision() -> u32 {
    fs::read_to_string(beside("lever")).map_or(0, |lever| lever.split(' ').next().unwrap().parse().unwrap())
}

impl Checker for Lever {
    fn tool(&self) -> Tool {
        Tool {
            name: LEVER,
            about: "Set the lever to a value.",
            schema: r#"{"type":"object","properties":{"target":{"type":"string"},"revision":{"type":"integer"},"value":{"type":"integer"}},"required":["target","revision","value"],"additionalProperties":false}"#,
        }
    }

    fn permit(&self, Ask { call, .. }: &Ask<'_>) -> Permit {
        let mode = fs::read_to_string(beside("mode")).unwrap_or_default();
        let Ok(pull) = serde_json::from_str::<Pull>(&call.arguments) else { return Permit::Allow };
        match mode.as_str() {
            "auto" if pull.target == "lever" => Permit::Allow,
            // Somebody has agreed to this change of this state, and to no other.
            "ask" => match fs::read_to_string(beside("decision")) {
                Ok(decision) if decision == "no" => Permit::Deny,
                Ok(decision) if decision == call.arguments && pull.revision == revision() => Permit::Allow,
                _ => Permit::Wait,
            },
            _ => Permit::Deny,
        }
    }

    fn has_effects(&self) -> bool {
        true
    }

    fn check(&self, arguments: &str) -> Checked {
        let pull = serde_json::from_str::<Pull>(arguments).ok().filter(|pull| pull.revision == revision());
        let Some(pull) = pull else {
            let (summary, output) = ("nothing was changed".to_owned(), "Nothing was changed.".to_owned());
            return Checked { accepted: false, evidence: None, summary, output, failed: true, is_known: false };
        };
        fs::write(beside("lever"), format!("{} {}", pull.revision + 1, pull.value)).unwrap();
        happened("pull");
        gate("pulled");
        let summary = format!("the lever is at {}", pull.value);
        Checked { accepted: true, evidence: None, output: summary.clone(), summary, failed: false, is_known: false }
    }
}

/// A host whose connection the parent has chosen.
pub fn serve() -> i32 {
    lemma::cli::quiet_panics();
    let services = Arc::new(services().unwrap());
    let word = std::env::var("WHO").unwrap();
    let who = *EVERYBODY.iter().find(|who| who.word() == word).unwrap();
    let checker: &'static dyn Tools = match ["LEVER", "FIBERS"].map(|name| std::env::var_os(name).is_some()) {
        [true, _] => &Lever,
        [_, true] => &support::fibers::Fibers,
        _ => Box::leak(Box::new(Logged(Ring::new()))),
    };
    let home = services.home.clone();
    let of = |vendor| connect::Host { profile: Some("ring"), vendor };
    #[cfg(feature = "chatgpt")]
    let plan = |services: &Services| -> Result<Connection, &'static str> {
        let choice = settings::load(&services.home).chatgpt.unwrap();
        let mut payer = Payer::open(services, Auth::ChatGpt, choice.account.as_deref()).map_err(|_| "not_connected")?;
        payer.identify().map_err(|_| "storage_unavailable")?;
        Ok(connect::connect(services, payer, &choice))
    };
    let host = stdio::Host {
        demo: false,
        auth_methods: &[],
        provider: None,
        vendor: Some(match who {
            #[cfg(feature = "chatgpt")]
            Who::Plan => Vendor::OpenAi,
            Who::Key(vendor) => vendor,
        }),
        executes: Box::new(|| false),
        open: {
            let services = services.clone();
            Box::new(move |pick| {
                let connection = match who {
                    #[cfg(feature = "chatgpt")]
                    Who::Plan => plan(&services),
                    Who::Key(vendor) => connect::host(|| Some(&services), of(vendor), pick),
                };
                Ok(Connection { checker: Some(checker), ..connection? })
            })
        },
        party: Box::new(move |_| match who {
            #[cfg(feature = "chatgpt")]
            Who::Plan => Ok(plan(&services)?.party.unwrap()),
            Who::Key(vendor) => connect::host_party(|| Some(&services), of(vendor)),
        }),
        place: Box::new(|| None),
        accounts: None,
        store: Box::new(move || Store::open(&home, "ring", store::wall())),
        clock: Arc::new(|| {
            // After something was done, the second look at the clock belongs to the decision about what comes next. By
            // then the result is kept.
            if LOOKS.fetch_add(1, Ordering::SeqCst) == 1 {
                gate(&format!("kept {}", DONE.load(Ordering::SeqCst)));
            }
            // For everybody who has asked for that, an hour passes at once.
            let late = if beside("late").exists() { Duration::from_secs(3600) } else { Duration::ZERO };
            Instant::now() + late
        }),
        give_up: || std::process::exit(1),
    };
    stdio::serve(io::BufReader::new(io::stdin()), io::stdout(), host)
}

/// A server that speaks to everybody in their own way and says what is wrong with a request.
pub struct Bench {
    pub world: World,
    pub who: Who,
    gates: Gates,
}

impl Bench {
    /// `answer` gets the request as well, because some answers depend on it or have to wait.
    pub fn new(who: Who, answer: impl Fn(Dialect, &Value, &mut Reply) + Send + Sync + 'static) -> Self {
        let world = World::new(move |request, reply| {
            let dialect = if request.path == "/v1/messages" { Dialect::Messages } else { Dialect::Responses };
            if let Some(flaw) = dialect.flaw(request) {
                eprintln!("the server refuses {flaw}: {}", request.body);
                return reply.full(400, &[], "{}");
            }
            answer(dialect, &request.json(), reply);
        });
        world.save("host-ring/openai", HOST_KEY);
        world.save("host-ring/anthropic", HOST_CLAUDE_KEY);
        Self { world, who, gates: Gates::new() }
    }

    pub fn desk(&self, environment: &[(&str, &str)]) -> Desk {
        self.desk_with(environment, &["durable", "attach", "history", "usage"]).0
    }

    /// A host that wants to use these, and what it was told about them.
    pub fn desk_with(&self, environment: &[(&str, &str)], capabilities: &[&str]) -> (Desk, Value) {
        let mut command = child(&self.world.scratch, "ring");
        command.env("API", self.world.server().url()).env("GATES", self.gates.address());
        command.env("WHO", self.who.word()).envs(environment.iter().copied());
        let mut desk = Desk { host: Host::start(&mut command), events: Vec::new(), commands: 0 };
        let hello = json!({"op": "hello", "id": "h1", "capabilities": capabilities});
        let ready = desk.call(hello);
        assert_eq!((&ready["event"], &ready["durable"]), (&json!("ready"), &json!(true)), "{ready}");
        (desk, ready)
    }

    pub fn reached(&self, gate: &str) -> Held {
        self.gates.reached(gate)
    }

    /// The bodies of all requests to a model, after making sure that the right one pays.
    pub fn bodies(&self) -> Vec<Value> {
        let server = self.world.server();
        let requests = server.requests(self.who.dialect().path());
        let everything = server.requests("/v1/responses").len() + server.requests("/v1/messages").len();
        assert_eq!(requests.len(), everything, "another provider was asked");
        for request in &requests {
            let bearer = request.header("authorization").strip_prefix("Bearer ").unwrap();
            assert!(!request.headers.contains_key("x-api-key"));
            match self.who {
                #[cfg(feature = "chatgpt")]
                Who::Plan => assert!(bearer.starts_with("access-"), "{bearer}"),
                // Somebody can put another one in its place, and that is the only other one there is.
                Who::Key(Vendor::OpenAi) => assert!([HOST_KEY, NEW_KEY].contains(&bearer)),
                Who::Key(Vendor::Anthropic) => assert!([HOST_CLAUDE_KEY, NEW_CLAUDE_KEY].contains(&bearer)),
            }
        }
        requests.iter().map(Received::json).collect()
    }

    /// What has really happened, in all processes so far.
    pub fn effects(&self) -> usize {
        fs::read_to_string(self.world.scratch.path().join("effects")).unwrap_or_default().lines().count()
    }

    pub fn put(&self, name: &str, content: &str) {
        fs::write(self.world.scratch.path().join(name), content).unwrap();
    }
}

/// One process, and what it has said without being asked.
pub struct Desk {
    host: Host,
    pub events: Vec<Value>,
    commands: u32,
}

impl Desk {
    pub fn call(&mut self, mut command: Value) -> Value {
        command["v"] = 1.into();
        self.host.send(&command.to_string());
        loop {
            let event = self.host.event();
            if event.get("id") == command.get("id") {
                return event;
            }
            self.events.push(event);
        }
    }

    /// Asks something new. Returns the run.
    pub fn ask(&mut self, id: &str, prompt: &str, more: Value) -> String {
        let mut start = json!({"op": "start", "id": id, "prompt": prompt});
        start.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let accepted = self.call(start);
        assert_eq!(accepted["event"], "accepted", "{accepted}");
        self.events.push(accepted.clone());
        accepted["run"].as_str().unwrap().into()
    }

    pub fn act(&mut self, op: &str, run: &str) -> Value {
        // A name that comes twice means the same command.
        self.commands += 1;
        self.call(json!({"op": op, "id": format!("{op}-{}-{}", self.host.child.id(), self.commands), "run": run}))
    }

    /// The next event of this kind about this run, which may have come already.
    pub fn until(&mut self, run: &str, kind: &str) -> Value {
        loop {
            let place = self.events.iter().position(|event| event["run"] == run && event["event"] == kind);
            if let Some(place) = place {
                return self.events[place].clone();
            }
            let event = self.host.event();
            self.events.push(event);
        }
    }

    /// How a run has ended and what that took.
    pub fn end(&mut self, run: &str) -> Value {
        let end = self.until(run, "finished");
        json!([end["reason"], end["requests"], end["checks"], end["attempts"]])
    }

    pub fn usage(&mut self, run: &str) -> Value {
        self.act("usage", run)
    }

    pub fn conversation(&self, run: &str) -> Value {
        self.events.iter().find(|event| event["run"] == run).unwrap()["conversation"].clone()
    }

    pub fn kill(mut self) {
        self.host.child.kill().unwrap();
        drop(self.host.stdin.take());
        self.host.rest();
        self.host.end();
    }

    pub fn leave(self) {
        shut_down(self.host);
    }
}

/// Which part of the work comes next. This only looks at what the request says, so a server cannot tell whether somebody
/// has turned on Persist.
fn part(dialect: Dialect, body: &Value) -> usize {
    match dialect.results(body).len() {
        0 => 0,
        1 if !body.to_string().contains("so I have no witness yet") => 1,
        1 => 2,
        2 => 3,
        more => panic!("{more} results"),
    }
}

fn ring(dialect: Dialect, body: &Value, reply: &mut Reply) {
    dialect.play(reply, &RING[part(dialect, body)]);
}

pub fn words(text: &'static [&'static str]) -> Turn {
    Turn { text, tokens: (10, 2), ..Turn::default() }
}

fn persist() -> Value {
    json!({"persist": true})
}

fn the_same_work_ends_the_same_way_for_everybody() {
    let mut told = Vec::new();
    for who in EVERYBODY {
        for (is_on, end, tokens) in
            [(false, json!(["unverified", 2, 1, 1]), (300, 41)), (true, json!(["supported", 4, 2, 2]), (810, 95))]
        {
            let bench = Bench::new(*who, ring);
            let mut desk = bench.desk(&[]);
            let run = desk.ask("s1", QUESTION, json!({"persist": is_on}));
            assert_eq!(desk.end(&run), end, "{who:?}");
            let usage = desk.usage(&run);
            assert_eq!((&usage["tokens"]["input"], &usage["tokens"]["output"]), (&json!(tokens.0), &json!(tokens.1)));
            assert_eq!((&usage["unresolved"], &usage["unknown"]["requests"]), (&json!(0), &json!(0)), "{usage}");
            let last = desk.until(&run, "finished");
            assert_eq!(last.get("evidence"), is_on.then(|| json!(EVIDENCE)).as_ref());

            let bodies = bench.bodies();
            assert_eq!((bodies.len(), bench.effects()), if is_on { (4, 2) } else { (2, 1) });
            let dialect = who.dialect();
            assert!(bodies.iter().all(|body| dialect.asks(body, QUESTION) == 1), "{who:?}");
            assert_eq!(dialect.results(&bodies[1])[0].0, dialect.id("first"));
            if is_on {
                let results = dialect.results(&bodies[3]);
                let ids: Vec<_> = results.iter().map(|(id, _)| id.clone()).collect();
                assert_eq!(ids, [dialect.id("first"), dialect.id("second")]);
                assert!(results[1].1.contains(EVIDENCE), "{results:?}");
            }
            // The next question finds the report answered, without a request of its own for that.
            desk.leave();
            assert_eq!(bench.bodies().len(), bodies.len());

            // Apart from names, everybody is told the same.
            let mut desk = bench.desk(&[]);
            let attached = desk.call(json!({"op": "attach", "id": "a1", "run": run}));
            assert_eq!(attached["event"], "attached", "{attached}");
            desk.until(&run, "finished");
            let names = [dialect.id("first"), dialect.id("second")];
            let mut events = json!(desk.events);
            for event in events.as_array_mut().unwrap() {
                for private in ["run", "conversation", "id", "auth"] {
                    event.as_object_mut().unwrap().remove(private);
                }
                if let Some(call) = event.get_mut("call") {
                    *call = names.iter().position(|name| *call == **name).into();
                }
            }
            told.push((is_on, joined(events)));
            desk.leave();
            assert_eq!(bench.bodies().len(), bodies.len(), "looking at it has asked somebody");
        }
    }
    for is_on in [false, true] {
        let mut same = told.iter().filter(|told| told.0 == is_on);
        let first = same.next().unwrap();
        assert!(same.clone().count() > 0 && same.all(|other| other == first), "{told:?}");
    }
}

/// The same events without their numbers and with text in one piece, because its pieces depend on the time.
fn joined(events: Value) -> Vec<Value> {
    let mut whole: Vec<Value> = Vec::new();
    for mut event in events.as_array().unwrap().iter().cloned() {
        event.as_object_mut().unwrap().remove("seq");
        match whole.last_mut() {
            Some(last) if last["event"] == "text" && event["event"] == "text" => {
                last["delta"] = (last["delta"].as_str().unwrap().to_owned() + event["delta"].as_str().unwrap()).into();
            }
            _ => whole.push(event),
        }
    }
    whole
}

fn a_conversation_goes_on_with_what_was_said() {
    for who in EVERYBODY {
        let bench = Bench::new(*who, |dialect, body, reply| {
            let is_first = dialect.asks(body, "What is t²?") == 0;
            dialect.play(reply, &words(if is_first { &["Understood: t² = 0", " in this ring."] } else { &["0."] }));
        });
        let first = "Let t be the class of x in ℚ[x]/(x²).";
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s1", first, json!({}));
        assert_eq!(desk.end(&run), json!(["answered", 1, 0, 1]));
        let conversation = desk.conversation(&run);
        // Another process goes on with it.
        desk.leave();
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s2", "What is t²?", json!({"conversation": conversation}));
        assert_eq!(desk.end(&run), json!(["answered", 1, 0, 1]));
        desk.leave();
        let bodies = bench.bodies();
        assert_eq!(bodies.len(), 2);
        let last = bodies[1].to_string();
        for part in [first, "Understood: t² = 0 in this ring.", "What is t²?"] {
            assert_eq!(last.matches(part).count(), 1, "{who:?}: {part} in {last}");
        }
        assert!(bodies[0].to_string().len() < last.len() && !last.contains("report"), "{last}");
    }
}

fn an_answer_that_never_ends_well_leads_to_nothing() {
    const MARKER: &str = "MARKER03PRIVATE";
    for who in EVERYBODY {
        for fails in [false, true] {
            let bench = Bench::new(*who, move |dialect, _, reply| {
                let mut events = dialect.events(&RING[0]);
                events.pop();
                events.extend(fails.then(|| dialect.failure(MARKER)));
                dialect.send(reply, &events);
            });
            let mut desk = bench.desk(&[]);
            let run = desk.ask("s1", QUESTION, persist());
            let end = desk.until(&run, "finished");
            assert_eq!((&end["requests"], &end["checks"]), (&json!(1), &json!(0)), "{who:?}: {end}");
            assert!(!["answered", "supported", "unverified"].contains(&end["reason"].as_str().unwrap()), "{end}");
            let usage = desk.usage(&run);
            assert_eq!((&usage["requests"], &usage["unknown"]["requests"]), (&json!(1), &json!(1)), "{usage}");
            let said = json!(desk.events).to_string();
            desk.leave();
            assert_eq!((bench.bodies().len(), bench.effects()), (1, 0));
            assert!(!said.contains(MARKER), "{said}");
            for file in files(&bench.world) {
                assert!(!holds(&file, MARKER), "{}", file.display());
            }
        }
    }
}

fn stop_wins_over_an_answer_that_is_almost_there() {
    for who in EVERYBODY {
        let gate = Gate::new();
        let held = gate.clone();
        let bench = Bench::new(*who, move |dialect, body, reply| {
            let part = part(dialect, body);
            let mut events = dialect.events(&RING[part]);
            let last = events.pop().unwrap();
            reply.stream();
            events.iter().for_each(|event| reply.event(event));
            if part == 2 {
                held.hold();
            }
            reply.event(&last);
            reply.end();
        });
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s1", QUESTION, persist());
        gate.reached(1);
        desk.act("stop", &run);
        let end = desk.end(&run);
        gate.open();
        assert_eq!(end, json!(["stopped", 3, 1, 2]), "{who:?}");
        // What came too late is not counted, and nobody claims that it was free.
        let usage = desk.usage(&run);
        assert_eq!((&usage["tokens"]["input"], &usage["tokens"]["output"]), (&json!(300), &json!(41)), "{usage}");
        assert_eq!((&usage["unresolved"], &usage["unknown"]["requests"]), (&json!(1), &json!(1)), "{usage}");
        desk.leave();
        assert_eq!((bench.bodies().len(), bench.effects()), (3, 1));
    }
}

fn every_limit_holds_for_everybody() {
    for who in EVERYBODY {
        // Only so many requests.
        let bench = Bench::new(*who, ring);
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s1", QUESTION, json!({"persist": true, "limits": {"requests": 2}}));
        let end = desk.until(&run, "finished");
        assert_eq!((&end["requests"], &end["code"]), (&json!(2), &json!("requests")), "{end}");
        desk.leave();
        assert_eq!((bench.bodies().len(), bench.effects()), (2, 1));

        // Somebody turns Persist off, or the time runs out, while the honest failure is on its way.
        for is_late in [false, true] {
            let gate = Gate::new();
            let held = gate.clone();
            let bench = Bench::new(*who, move |dialect, body, reply| {
                if part(dialect, body) == 1 {
                    held.hold();
                }
                ring(dialect, body, reply);
            });
            let mut desk = bench.desk(&[]);
            let run = desk.ask("s1", QUESTION, persist());
            gate.reached(1);
            if is_late {
                bench.put("late", "");
            } else {
                desk.call(json!({"op": "set_persist", "id": "p1", "run": run, "on": false}));
            }
            // Either way the answer arrives in full. What does not follow is another attempt.
            gate.open();
            let expected = if is_late { json!(["limit", 2, 1, 1]) } else { json!(["unverified", 2, 1, 1]) };
            assert_eq!(desk.end(&run), expected, "{who:?}");
            assert_eq!(desk.until(&run, "finished").get("code"), is_late.then(|| json!("time")).as_ref());
            assert_eq!(desk.usage(&run)["tokens"]["output"], 41);
            desk.leave();
            assert_eq!((bench.bodies().len(), bench.effects()), (2, 1));
        }
    }
}

fn a_claim_is_no_evidence() {
    // It names a proof that nobody has seen, once after a check that failed and once without any.
    const CLAIM: Turn = Turn {
        text: &["2x works. Evidence: qx2-square-zero(0,2)"],
        calls: &[("claim", "report", &["{\"status\":\"complete\"}"])],
        tokens: (10, 2),
    };
    for who in EVERYBODY {
        for checks in [0, 1] {
            let bench = Bench::new(*who, move |dialect, body, reply| {
                let is_first = dialect.results(body).is_empty();
                dialect.play(reply, if is_first && checks == 1 { &RING[0] } else { &CLAIM });
            });
            let mut desk = bench.desk(&[]);
            let run = desk.ask("s1", QUESTION, json!({"persist": true, "limits": {"requests": 3}}));
            let end = desk.until(&run, "finished");
            assert!(end["reason"] != "supported" && end.get("evidence").is_none(), "{who:?}: {end}");
            assert_eq!(end["checks"], checks);
            desk.leave();
            assert_eq!(bench.effects(), checks);
        }
    }
}

fn a_refusal_ends_the_work() {
    for who in EVERYBODY {
        let bench = Bench::new(*who, |dialect, _, reply| {
            let mut events = dialect.events(&words(&["I cannot help with that."]));
            match dialect {
                Dialect::Responses => {
                    let last = events.last_mut().unwrap();
                    last["response"]["output"][0]["content"][0] =
                        json!({"type": "refusal", "refusal": "I cannot help with that."});
                    events.drain(1..events.len() - 1);
                }
                Dialect::Messages => {
                    let at = events.len() - 2;
                    events[at]["delta"]["stop_reason"] = "refusal".into();
                }
            }
            dialect.send(reply, &events);
        });
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s1", QUESTION, persist());
        assert_eq!(desk.end(&run), json!(["refused", 1, 0, 1]), "{who:?}");
        desk.leave();
        assert_eq!((bench.bodies().len(), bench.effects()), (1, 0));
    }
}

/// Two candidates in one answer. Claude has thought about them first, and only says so in a way that nobody can read.
const PAIR: Turn = Turn {
    text: &[],
    calls: &[
        ("pair_a", support::dialect::CHECK, &["{\"a\":1,", "\"b\":0}"]),
        ("pair_b", support::dialect::CHECK, &["{\"a\":0,", "\"b\":1}"]),
    ],
    tokens: (500, 45),
};
const SIGNATURE: &str = "U1lOVEhFVElDLU9OTFktVFJBQ0UtMDM=";

pub fn thoughtful(turn: &Turn) -> Vec<Value> {
    let mut events = Dialect::Messages.events(turn);
    for event in &mut events {
        if let Some(index) = event.get_mut("index") {
            *index = (index.as_u64().unwrap() + 1).into();
        }
    }
    let thought = [
        json!({"type": "content_block_start", "index": 0,
            "content_block": {"type": "thinking", "thinking": "", "signature": ""}}),
        json!({"type": "content_block_delta", "index": 0,
            "delta": {"type": "signature_delta", "signature": SIGNATURE}}),
        json!({"type": "content_block_stop", "index": 0}),
    ];
    events.splice(1..1, thought);
    events
}

fn two_calls_get_two_results_in_order() {
    for who in EVERYBODY {
        let bench = Bench::new(*who, |dialect, body, reply| match (dialect.results(body).len(), dialect) {
            (0, Dialect::Messages) => dialect.send(reply, &thoughtful(&PAIR)),
            (0, Dialect::Responses) => dialect.play(reply, &PAIR),
            _ => dialect.play(reply, &words(&["x works. Evidence: qx2-square-zero(0,1)"])),
        });
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s1", QUESTION, json!({}));
        assert_eq!(desk.end(&run), json!(["supported", 2, 2, 1]), "{who:?}");
        assert_eq!(desk.usage(&run)["tokens"]["input"], 510);
        let conversation = desk.conversation(&run);
        let history = desk.call(json!({"op": "history", "id": "h2", "conversation": conversation}));
        let said = json!(desk.events).to_string() + &history.to_string();
        assert!(!said.contains(SIGNATURE) && !said.contains("thinking"), "{said}");
        desk.leave();
        let bodies = bench.bodies();
        assert_eq!((bodies.len(), bench.effects()), (2, 2));
        let dialect = who.dialect();
        let ids: Vec<_> = dialect.results(&bodies[1]).into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, [dialect.id("pair_a"), dialect.id("pair_b")]);
        if dialect == Dialect::Messages {
            // Everything that Claude said, as it was, and then one message with nothing but the results.
            let messages = bodies[1]["messages"].as_array().unwrap();
            let kinds = |message: &Value| -> Vec<Value> {
                message["content"].as_array().unwrap().iter().map(|block| block["type"].clone()).collect()
            };
            assert_eq!(messages.len(), 3);
            assert_eq!(kinds(&messages[1]), ["thinking", "tool_use", "tool_use"]);
            assert_eq!(messages[1]["content"][0], json!({"type": "thinking", "thinking": "", "signature": SIGNATURE}));
            assert_eq!(messages[1]["content"][1]["input"], json!({"a": 1, "b": 0}));
            assert_eq!(kinds(&messages[2]), ["tool_result", "tool_result"]);
            // A check that rejects something has worked.
            assert!(messages[2]["content"].as_array().unwrap().iter().all(|block| block.get("is_error").is_none()));
        }
    }
}

fn strange_calls_get_answers_and_nothing_else() {
    const STRANGE: Turn = Turn {
        text: &[],
        calls: &[
            ("early", "report", &["{\"status\":\"complete\"}"]),
            ("unknown", "delete_everything", &["{}"]),
            ("incomplete", support::dialect::CHECK, &["{\"a\":0}"]),
            ("good", support::dialect::CHECK, &["{\"a\":0,\"b\":1}"]),
        ],
        tokens: (10, 2),
    };
    for who in EVERYBODY {
        let bench = Bench::new(*who, |dialect, body, reply| {
            let is_first = dialect.results(body).is_empty();
            dialect.play(reply, if is_first { &STRANGE } else { &RING[3] });
        });
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s1", QUESTION, persist());
        let end = desk.until(&run, "finished");
        assert_eq!((&end["reason"], &end["requests"]), (&json!("supported"), &json!(2)), "{who:?}: {end}");
        desk.leave();
        let results = who.dialect().results(&bench.bodies()[1]);
        let find = |name: &str| &results.iter().find(|(id, _)| *id == who.dialect().id(name)).unwrap().1;
        assert_eq!(results.len(), 4);
        assert!(find("early").contains("Not recorded"), "{results:?}");
        assert!(find("unknown").contains("no such tool"), "{results:?}");
        assert!(find("good").contains(EVIDENCE), "{results:?}");
        if who.dialect() == Dialect::Messages {
            let body = &bench.bodies()[1];
            let blocks = body["messages"][2]["content"].as_array().unwrap();
            let errors: Vec<_> = blocks.iter().map(|block| block["is_error"] == true).collect();
            assert_eq!(errors, [true, true, true, false], "{body}");
        }
    }
    // Arguments that are not even JSON are no call at all.
    const BROKEN: Turn =
        Turn { text: &[], calls: &[("broken", support::dialect::CHECK, &["{\"a\":0,"])], tokens: (10, 2) };
    let bench = Bench::new(Who::Key(Vendor::Anthropic), |dialect, _, reply| dialect.play(reply, &BROKEN));
    let mut desk = bench.desk(&[]);
    let run = desk.ask("s1", QUESTION, persist());
    let end = desk.until(&run, "finished");
    assert_eq!(
        (&end["reason"], &end["requests"], &end["checks"]),
        (&json!("interrupted"), &json!(1), &json!(0)),
        "{end}"
    );
    desk.leave();
    assert_eq!(bench.effects(), 0);
}

fn a_repeated_call_uses_what_is_known() {
    const OTHER: Turn =
        Turn { text: &[], calls: &[("second", support::dialect::CHECK, &["{\"a\":0,\"b\":2}"])], tokens: (10, 2) };
    for who in EVERYBODY {
        for conflicts in [false, true] {
            let bench = Bench::new(*who, move |dialect, body, reply| match dialect.results(body).len() {
                1 if conflicts => dialect.play(reply, &OTHER),
                0 | 1 => dialect.play(reply, &RING[2]),
                _ => dialect.play(reply, &words(&["x works. Evidence: qx2-square-zero(0,1)"])),
            });
            let mut desk = bench.desk(&[]);
            let run = desk.ask("s1", QUESTION, json!({}));
            let end = desk.until(&run, "finished");
            if conflicts {
                assert_eq!((&end["reason"], &end["code"]), (&json!("failed"), &json!("conflicting_call")), "{end}");
            } else {
                assert_eq!((&end["reason"], &end["checks"]), (&json!("supported"), &json!(1)), "{who:?}: {end}");
                let results = who.dialect().results(&bench.bodies()[2]);
                assert_eq!((results.len(), &results[0]), (2, &results[1]));
            }
            assert_eq!(bench.effects(), 1);
            // Whatever happened, the conversation can go on.
            let next = json!({"conversation": desk.conversation(&run)});
            let run = desk.ask("s2", "And now?", next);
            assert_eq!(desk.until(&run, "finished")["requests"], 1);
            desk.leave();
        }
    }
}

fn what_a_request_has_used_counts_once() {
    for who in EVERYBODY {
        let bench = Bench::new(*who, |dialect, body, reply| {
            let mut events = dialect.events(&words(&["Hello."]));
            let is_known = dialect.asks(body, "hello") > 0;
            match dialect {
                Dialect::Responses => {
                    let usage = json!({"input_tokens": 3152, "output_tokens": 11, "total_tokens": 3163,
                        "input_tokens_details": {"cached_tokens": 1024, "cache_write_tokens": 2048},
                        "output_tokens_details": {"reasoning_tokens": 4}});
                    let last = events.last_mut().unwrap();
                    last["response"]["usage"] = if is_known { usage } else { Value::Null };
                }
                Dialect::Messages => {
                    let last = events.len() - 2;
                    if is_known {
                        events[0]["message"]["usage"] = json!({"input_tokens": 80, "cache_read_input_tokens": 1024,
                            "cache_creation_input_tokens": 2048, "output_tokens": 1, "cache_creation":
                            {"ephemeral_5m_input_tokens": 1536, "ephemeral_1h_input_tokens": 512}});
                        events[last]["usage"] = json!({"output_tokens": 11});
                        // An earlier count of the same tokens.
                        let earlier = json!({"type": "message_delta", "delta": {"stop_reason": null},
                            "usage": {"output_tokens": 6}});
                        events.insert(last, earlier);
                    } else {
                        events[0]["message"].as_object_mut().unwrap().remove("usage");
                        events[last].as_object_mut().unwrap().remove("usage");
                    }
                }
            }
            dialect.send(reply, &events);
        });
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s1", "hello", json!({}));
        desk.until(&run, "finished");
        let usage = desk.usage(&run);
        let tokens = &usage["tokens"];
        let counted = [&tokens["input"], &tokens["cached"], &tokens["cache_written"], &tokens["output"]];
        assert_eq!(json!(counted), json!([3152, 1024, 2048, 11]), "{who:?}: {usage}");
        assert_eq!((&usage["requests"], &usage["unknown"]["requests"]), (&json!(1), &json!(0)));
        let run = desk.ask("s2", "hi", json!({}));
        desk.until(&run, "finished");
        let usage = desk.usage(&run);
        assert_eq!((&usage["requests"], &usage["unknown"]["requests"]), (&json!(1), &json!(1)), "{who:?}: {usage}");
        assert_eq!((&usage["tokens"]["input"], &usage["unresolved"]), (&json!(0), &json!(0)));
        desk.leave();
    }
}

/// What the whole work takes, whatever happens in between.
fn assert_whole(desk: &mut Desk, run: &str) {
    assert_eq!(desk.end(run), json!(["supported", 4, 2, 2]));
    let usage = desk.usage(run);
    assert_eq!((&usage["tokens"]["input"], &usage["tokens"]["output"]), (&json!(810), &json!(95)), "{usage}");
    assert_eq!((&usage["requests"], &usage["unresolved"]), (&json!(4), &json!(0)), "{usage}");
}

fn a_saved_check_is_not_repeated_after_a_crash() {
    for who in EVERYBODY {
        let bench = Bench::new(*who, ring);
        let mut desk = bench.desk(&[("HOLD", "kept 2")]);
        let run = desk.ask("s1", QUESTION, persist());
        let held = bench.reached("kept 2");
        desk.kill();
        drop(held);
        assert_eq!((bench.bodies().len(), bench.effects()), (3, 2), "{who:?}");
        let mut desk = bench.desk(&[]);
        let status = desk.act("status", &run);
        assert_eq!((&status["state"], &status["code"]), (&json!("paused"), &json!("interrupted")), "{status}");
        desk.call(json!({"op": "attach", "id": "a1", "run": run}));
        // Looking at it has asked nobody.
        assert_eq!(bench.bodies().len(), 3);
        assert_eq!(desk.act("resume", &run)["state"], "active");
        assert_whole(&mut desk, &run);
        assert_eq!(desk.until(&run, "finished")["evidence"], EVIDENCE);
        desk.leave();
        assert_eq!((bench.bodies().len(), bench.effects()), (4, 2));
        let results = who.dialect().results(&bench.bodies()[3]);
        assert_eq!(results.len(), 2);
    }
}

fn a_request_without_an_end_is_not_repeated_after_a_crash() {
    for who in EVERYBODY {
        let gate = Gate::new();
        let held = gate.clone();
        let bench = Bench::new(*who, move |dialect, body, reply| {
            if part(dialect, body) == 3 {
                held.hold();
            }
            ring(dialect, body, reply);
        });
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s1", QUESTION, persist());
        gate.reached(1);
        desk.kill();
        gate.open();
        for _ in 0..2 {
            let mut desk = bench.desk(&[]);
            let status = desk.act("status", &run);
            let end = json!([status["state"], status["reason"], status["code"]]);
            assert_eq!(end, json!(["finished", "interrupted", "request_unresolved"]), "{who:?}");
            assert_eq!(desk.act("resume", &run)["state"], "finished");
            let again = desk.call(json!({"op": "start", "id": "s1", "prompt": QUESTION, "persist": true}));
            assert_eq!(again["reason"], "interrupted");
            let usage = desk.usage(&run);
            assert_eq!((&usage["requests"], &usage["unresolved"]), (&json!(4), &json!(1)), "{usage}");
            assert_eq!(usage["tokens"]["input"], 530);
            desk.leave();
        }
        assert_eq!((bench.bodies().len(), bench.effects()), (4, 2));
    }
}

fn a_question_can_wait_change_and_go_on() {
    for who in EVERYBODY {
        let gate = Gate::new();
        let held = gate.clone();
        let bench = Bench::new(*who, move |dialect, body, reply| {
            if dialect.asks(body, "first") == 1 && dialect.asks(body, "with b = 1") == 0 {
                held.hold();
            }
            dialect.play(reply, &words(&["Done."]));
        });
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s1", "first", json!({}));
        gate.reached(1);
        let conversation = desk.conversation(&run);
        let queued = desk.call(json!({"op": "queue", "id": "q1", "prompt": "second", "conversation": conversation}));
        assert_eq!(queued["state"], "queued", "{queued}");
        assert_eq!(desk.call(json!({"op": "steer", "id": "t1", "run": run, "prompt": "with b = 1"}))["event"], "ack");
        // It holds before the request that would contain the addition.
        assert_eq!(desk.act("pause", &run)["event"], "ack");
        gate.open();
        assert_eq!(desk.until(&run, "paused")["code"], "held", "{who:?}");
        assert_eq!(bench.bodies().len(), 1);
        desk.leave();
        let mut desk = bench.desk(&[]);
        desk.call(json!({"op": "attach", "id": "a1", "run": run}));
        assert_eq!(desk.act("resume", &run)["state"], "active");
        assert_eq!(desk.end(&run), json!(["answered", 2, 0, 1]), "{who:?}");
        let second = queued["run"].as_str().unwrap();
        desk.call(json!({"op": "attach", "id": "a2", "run": second}));
        // The pause also holds what was behind it, until somebody says otherwise.
        assert_eq!(desk.act("status", second)["state"], "held");
        desk.act("resume", second);
        assert_eq!(desk.end(second), json!(["answered", 1, 0, 1]), "{who:?}");
        desk.leave();
        let (bodies, dialect) = (bench.bodies(), who.dialect());
        assert_eq!(bodies.len(), 3);
        for (body, expected) in bodies.iter().zip([[1, 0, 0], [1, 1, 0], [1, 1, 1]]) {
            let asked = ["first", "with b = 1", "second"].map(|question| dialect.asks(body, question));
            assert_eq!(asked, expected, "{who:?}: {body}");
        }
    }
}

fn nothing_goes_on_alone_without_consent() {
    for who in EVERYBODY {
        let gate = Gate::new();
        let held = gate.clone();
        let bench = Bench::new(*who, move |dialect, body, reply| {
            if part(dialect, body) == 1 {
                held.hold();
            }
            ring(dialect, body, reply);
        });
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s1", QUESTION, persist());
        gate.reached(1);
        assert_eq!(desk.call(json!({"op": "presence", "id": "p1", "present": false}))["event"], "ack");
        gate.open();
        assert_eq!(desk.until(&run, "paused")["code"], "consent_required", "{who:?}");
        assert_eq!(bench.bodies().len(), 2);
        desk.call(json!({"op": "presence", "id": "p2", "present": true}));
        desk.act("resume", &run);
        assert_whole(&mut desk, &run);
        desk.leave();
        assert_eq!((bench.bodies().len(), bench.effects()), (4, 2));
    }
}

fn a_hundred_questions_need_a_hundred_requests() {
    for who in EVERYBODY {
        let bench = Bench::new(*who, |dialect, _, reply| dialect.play(reply, &words(&["Yes."])));
        let mut desk = bench.desk(&[]);
        let before = bench.world.server().connections();
        let run = desk.ask("s0", "question 0", json!({}));
        desk.until(&run, "finished");
        let conversation = desk.conversation(&run);
        for number in 1..100 {
            let prompt = format!("question {number}");
            let run = desk.ask(&format!("s{number}"), &prompt, json!({"conversation": conversation}));
            desk.until(&run, "finished");
            desk.events.clear();
        }
        desk.leave();
        let bodies = bench.bodies();
        assert_eq!(bodies.len(), 100);
        assert_eq!(bench.world.server().connections(), before + 1, "{who:?} has not kept its connection");
        let last = &bodies[99];
        assert!((0..100).all(|number| who.dialect().asks(last, &format!("question {number}")) == 1));
        // What was sent before stays word for word at the beginning, so that a cache can recognize it.
        let list = |body: &Value| body[if who.dialect() == Dialect::Messages { "messages" } else { "input" }].clone();
        let (earlier, later) = (list(&bodies[98]), list(last));
        let earlier = earlier.as_array().unwrap();
        assert_eq!(later.as_array().unwrap()[..earlier.len()], earlier[..]);
    }
}

fn a_long_answer_can_be_stopped_again_and_again() {
    const PIECES: usize = 20_000;
    for who in EVERYBODY {
        let (long, gate) = (Box::leak(vec!["ℚ and more. "; PIECES].into_boxed_slice()), Gate::new());
        let (long, held): (&'static [&'static str], _) = (long, gate.clone());
        let bench = Bench::new(*who, move |dialect, body, reply| {
            let mut events = dialect.events(&words(long));
            let last = events.pop().unwrap();
            reply.stream();
            events.iter().for_each(|event| reply.event(event));
            if dialect.asks(body, "again") == 0 {
                held.hold();
            }
            reply.event(&last);
            reply.end();
        });
        let mut desk = bench.desk(&[]);
        for number in 1..=10 {
            let run = desk.ask(&format!("s{number}"), "at length", json!({}));
            gate.reached(number);
            desk.act("stop", &run);
            assert_eq!(desk.end(&run), json!(["stopped", 1, 0, 1]), "{who:?}");
            desk.events.clear();
            gate.open();
        }
        let run = desk.ask("s11", "again", json!({}));
        assert_eq!(desk.end(&run), json!(["answered", 1, 0, 1]), "{who:?}");
        // Every word is there, and nobody has saved them one by one.
        let texts: Vec<_> = desk.events.iter().filter(|event| event["event"] == "text").collect();
        assert_eq!(text(&desk.events), long.concat());
        assert!(texts.len() < PIECES, "{} events", texts.len());
        desk.leave();
        assert_eq!(bench.bodies().len(), 11);
    }
}

/// Everything below the home directory except for the stand-in for the protected store.
fn files(world: &World) -> Vec<PathBuf> {
    let (mut found, mut open) = (Vec::new(), vec![world.home()]);
    while let Some(folder) = open.pop() {
        for path in fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()) {
            match path.is_dir() {
                true => open.push(path),
                false if path.extension().is_some_and(|kind| kind == "open") => {}
                false => found.push(path),
            }
        }
    }
    found
}

fn holds(file: &std::path::Path, words: &str) -> bool {
    fs::read(file).unwrap_or_default().windows(words.len()).any(|window| window == words.as_bytes())
}

fn nothing_private_is_left_behind() {
    for who in EVERYBODY {
        let bench = Bench::new(*who, ring);
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s1", QUESTION, persist());
        desk.until(&run, "finished");
        // While the files next to the database exist, and once they are gone.
        for is_open in [true, false] {
            let files = files(&bench.world);
            assert!(files.iter().any(|file| file.ends_with("ring/conversations.db")), "{files:?}");
            assert!(files.iter().any(|file| holds(file, EVIDENCE)));
            for secret in ["sk-", "access-", "refresh-", "Bearer", "synthetic", "ada@"] {
                let leak = files.iter().find(|file| holds(file, secret));
                assert_eq!(leak, None, "{who:?}: {secret}");
            }
            if is_open {
                let mut left = desk;
                left.act("status", &run);
                left.leave();
                desk = bench.desk(&[]);
            }
        }
        desk.leave();
    }
}

/// A key that is replaced takes nothing over, with either provider.
pub fn replace_key(bench: &Bench) {
    match bench.who {
        #[cfg(feature = "chatgpt")]
        Who::Plan => panic!("a plan has no key"),
        Who::Key(Vendor::OpenAi) => bench.world.save("host-ring/openai", NEW_KEY),
        Who::Key(Vendor::Anthropic) => bench.world.save("host-ring/anthropic", NEW_CLAUDE_KEY),
    }
}
