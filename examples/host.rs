//! The smallest program that does everything a host has to do, see `docs/protocol.md`. It has one document in memory, lets a
//! model read and change it, and asks in the console before anything changes or runs.
//!
//!     cargo run --example host -- C:\FOLDER\lemma.exe my-program "Correct the formula."
//!
//! The profile needs a key: `lemma key set --profile my-program --provider openai`. Without one it says so and ends.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};

use serde_json::{Value, json};

struct Host {
    child: Child,
    input: ChildStdin,
    /// Somebody always reads, whatever this program is doing.
    lines: Receiver<Value>,
    /// What came while somebody waited for an answer.
    waiting: Vec<Value>,
}

/// A name that no other command of this profile ever had.
fn name() -> String {
    format!("{:016x}{:016x}", RandomState::new().hash_one(0), RandomState::new().hash_one(1))
}

impl Host {
    fn start(program: &str, profile: &str) -> Self {
        let mut child = Command::new(program)
            .args(["serve", "--stdio", "--profile", profile])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("lemma starts");
        let (input, output) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        let (send, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if send.send(serde_json::from_str(&line).expect("one object in each line")).is_err() {
                    break;
                }
            }
        });
        Self { child, input, lines, waiting: Vec::new() }
    }

    /// Sends a command and waits for its own answer. Events can come before that.
    fn call(&mut self, op: &str, mut command: Value) -> Value {
        let id = name();
        (command["v"], command["op"], command["id"]) = (json!(1), json!(op), json!(id));
        writeln!(self.input, "{command}").and_then(|()| self.input.flush()).expect("lemma listens");
        loop {
            let line = self.lines.recv().expect("lemma answers");
            if line["id"] == *id {
                return line;
            }
            self.waiting.push(line);
        }
    }

    fn event(&mut self) -> Value {
        if self.waiting.is_empty() { self.lines.recv().expect("lemma is there") } else { self.waiting.remove(0) }
    }
}

/// One text, and what has become of every change. A real host keeps both on the disk, together.
struct Document {
    text: String,
    revision: u32,
    entries: HashMap<String, Value>,
}

impl Document {
    fn answer(&mut self, request: &Value) -> Value {
        let operation = request["operation"].as_str().unwrap();
        if let Some(before) = self.entries.get(operation) {
            return before.clone();
        }
        let is_order = request["event"] == "request";
        let arguments = &request["arguments"];
        let refused = |code: &str| json!({"outcome": "refused", "code": code});
        let revision = format!("r{}", self.revision);
        let answer = match request["tool"].as_str().unwrap() {
            // Whoever asks about a change that this has never heard of gets a no for good.
            _ if !is_order => refused("cancelled"),
            "list_documents" => json!({"outcome": "completed", "result":
                {"documents": [{"document": "main.tex", "name": "main.tex", "kind": "tex"}]}}),
            _ if arguments["document"] != "main.tex" => refused("not_found"),
            "read_document" => {
                let (start, all) = (arguments["start"].as_u64().unwrap() as usize, self.text.len());
                let Some(rest) = self.text.get(start..) else { return refused("invalid") };
                let most = request["most_bytes"].as_u64().unwrap() as usize;
                let text = &rest[..rest.floor_char_boundary(most.min(rest.len()))];
                let line = self.text[..start].matches('\n').count() + 1;
                json!({"outcome": "completed", "result": {"document": "main.tex", "kind": "tex", "revision": revision,
                    "start": start, "end": start + text.len(), "line": line, "total": all, "text": text}})
            }
            "edit_document" if arguments["revision"] != *revision => refused("conflict"),
            "edit_document" => {
                let changes: Vec<_> = arguments["changes"].as_array().unwrap().iter().collect();
                let [change] = changes[..] else { return refused("unsupported") };
                let (old, new) = (change["old"].as_str().unwrap(), change["new"].as_str().unwrap());
                match self.text.matches(old).count() {
                    0 => refused("no_match"),
                    1 => {
                        let start = self.text.find(old).unwrap();
                        self.text = self.text.replacen(old, new, 1);
                        self.revision += 1;
                        json!({"outcome": "completed", "result": {"document": "main.tex", "revision": format!("r{}", self.revision),
                            "changes": [{"start": start, "end": start + new.len()}]}})
                    }
                    _ => refused("ambiguous"),
                }
            }
            _ => refused("unsupported"),
        };
        if operation.contains('.') {
            self.entries.insert(operation.to_owned(), answer.clone());
        }
        answer
    }
}

fn agrees(event: &Value) -> bool {
    println!("\n{}\nIs that all right? (y/n)", serde_json::to_string_pretty(&event["operations"]).unwrap());
    let mut said = String::new();
    std::io::stdin().read_line(&mut said).is_ok() && said.trim() == "y"
}

fn main() {
    run(&std::env::args().skip(1).collect::<Vec<_>>());
}

pub fn run(arguments: &[String]) {
    let [program, profile, prompt] = arguments else { panic!("host LEMMA.EXE PROFILE PROMPT") };
    let mut document =
        Document { text: "Let $x^2=0$.\nThen $(1+x)^2=1+x^2$.\n".into(), revision: 1, entries: HashMap::new() };
    let mut host = Host::start(program, profile);
    let wants = ["workspace", "approvals", "edits", "services", "computation", "evidence", "binding", "accounts"];
    let ready = host.call("hello", json!({"capabilities": wants, "requires": ["durable", "recovery"]}));
    assert_eq!((&ready["event"], &ready["durable"]), (&json!("ready"), &json!(true)), "{ready}");
    let can_compute = ready["capabilities"].as_array().unwrap().contains(&json!("computation"));
    println!("Lemma {}, programs: {can_compute}", host.call("services", json!({}))["lemma"]);

    // The user has to have said both of these. Here somebody has done that by starting this program.
    let workspace = json!({"project": "example", "permission": "ask", "trusted": true});
    let mut start = json!({"prompt": prompt, "workspace": workspace});
    if can_compute {
        start["computation"] = json!({"permission": "ask", "keep": true});
    }
    let accepted = host.call("start", start);
    if accepted["event"] == "accepted" {
        follow(&mut host, &mut document);
    } else {
        println!("Nothing was sent: {}", accepted["code"]);
    }
    println!("{}", document.text);
    host.call("shutdown", json!({}));
    drop(host.input);
    assert!(host.child.wait().unwrap().success());
}

/// Does what Lemma asks for until the question is over.
fn follow(host: &mut Host, document: &mut Document) {
    let mut asked = Value::Null;
    loop {
        let event = host.event();
        match event["event"].as_str().unwrap() {
            "text" => print!("{}", event["delta"].as_str().unwrap()),
            "request" | "reconcile" | "withdraw" => {
                let mut answer = document.answer(&event);
                (answer["run"], answer["operation"]) = (event["run"].clone(), event["operation"].clone());
                host.call("result", answer);
            }
            "approval_required" => asked = event,
            "paused" if event["code"] == "approval_required" => {
                let op = if agrees(&asked) { "approve" } else { "reject" };
                let decided =
                    host.call(op, json!({"run": asked["run"], "approval": asked["approval"], "trusted": true}));
                assert_eq!(decided["state"], "active", "{decided}");
            }
            "paused" | "finished" => {
                println!("\n{} {} {}", event["event"], event["reason"], event["code"]);
                return;
            }
            _ => {}
        }
    }
}
