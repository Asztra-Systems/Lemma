//! The only module that contacts other machines.
//!
//! Each request has a thread of its own for everything that can block, so Stop never waits for a server. Shutting the
//! socket down would not be enough: on Windows, whoever already waits for data goes on waiting until the other side
//! closes too. Nothing is ever sent twice, and no redirect is followed.

use std::cell::Cell;
use std::io::{self, Cursor, ErrorKind, Read};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ureq::config::ConfigBuilder;
use ureq::http::{HeaderMap, HeaderValue, header};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::typestate::AgentScope;
use ureq::{Agent, SendBody, Timeout};

use crate::cancel::{Cancel, OnTrip, lock};

#[cfg(test)]
#[path = "../tests/support/tls.rs"]
#[allow(dead_code)]
mod tls;

const USER_AGENT: &str = concat!("lemma/", env!("CARGO_PKG_VERSION"));
/// A model that thinks hard may be silent for minutes.
const LONGEST_SILENCE: Duration = Duration::from_secs(600);
/// How long a server may refuse to take the next few kilobytes, or to send those of a file.
const LONGEST_STALL: Duration = Duration::from_secs(60);
/// How long the end of a finished response may take before its connection is given up.
const LAST_BYTES: Duration = Duration::from_millis(100);
/// The longest pause that a server is believed to ask for, in seconds: 31 days.
const LONGEST_PAUSE: u64 = 31 * 24 * 60 * 60;
const CHUNK_BYTES: usize = 16 * 1024;
const IDLE_AGENTS: usize = 4;

/// Sends requests and keeps finished connections for the next ones.
pub struct Client {
    /// An agent can only be shut down as a whole, so each request in flight has one to itself.
    idle: Arc<Mutex<Vec<Agent>>>,
    https_only: bool,
    is_direct: bool,
}

/// A POST if it has a body, otherwise a GET.
pub struct Request<'a> {
    pub url: &'a str,
    pub bearer: Option<&'a str>,
    /// What else this server needs to know. Nothing in here is a secret.
    pub headers: &'a [(&'static str, &'a str)],
    /// The content type and the content.
    pub body: Option<(&'static str, Vec<u8>)>,
}

/// Why there is no response, or no more of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    Stopped,
    /// The deadline has passed. The request may have been accepted.
    Late,
    /// The deadline has passed, and nothing was sent.
    TooLate,
    /// Nothing was sent.
    Unreachable,
    /// The server could not prove who it is. Nothing was sent.
    Untrusted,
    /// Nothing has come for as long as anybody here waits, or nothing was taken. The request may have been accepted.
    Silent,
    /// The server has properly come to an end, but what it said until then is not all of it.
    Ended,
    /// The connection broke off after the request may have been accepted. Who did that is unknown: the library reports a
    /// server that hangs up and a network that fails in the same way.
    Broken,
    TooLarge,
}

/// When a response came, counted from the moment at which its request was handed over. None of this says what was in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Course {
    /// When the request was handed over. Everything else is counted from here.
    pub begun: Option<Instant>,
    /// The size of the request in bytes.
    pub sent: u64,
    /// When the server began to answer.
    pub head: Option<Duration>,
    /// When something came after that for the first time and for the last time, whatever it was.
    pub first_data: Option<Duration>,
    pub data: Option<Duration>,
    /// When the first and the last event came that made sense.
    pub first_event: Option<Duration>,
    pub event: Option<Duration>,
    pub events: u64,
    /// When the first words came that a person can read.
    pub text: Option<Duration>,
    /// The longest wait for something to come.
    pub silence: Duration,
    /// The event with which the server has said that this is the end. Without one, a response is never complete.
    pub end: Option<&'static str>,
    pub total: Duration,
    /// Whether the server's name for this request is `known`, or is `withheld` because it does not look like one.
    pub id: Option<&'static str>,
    pub status: Option<u16>,
    /// Something in what the response says about its usage makes no sense.
    pub has_odd_usage: bool,
}

pub struct Response {
    pub status: u16,
    /// When the request was handed over.
    pub begun: Instant,
    /// What is known by now.
    pub course: Course,
    /// The server's name for this request, if it looks like one.
    pub id: Option<String>,
    /// Seconds to wait before asking again.
    pub retry_after: Option<u64>,
    /// The size of the content, if the server says so.
    pub length: Option<u64>,
    /// Where it sends somebody who wants this. Nobody here goes there by itself.
    pub location: Option<String>,
    /// The server says itself where the response ends. Otherwise that is wherever the connection does.
    is_framed: bool,
    exchange: Exchange,
}

/// What the thread of a request hands over.
enum Part {
    Head {
        status: u16,
        id: Option<String>,
        has_name: bool,
        retry_after: Option<u64>,
        length: Option<u64>,
        location: Option<String>,
        is_framed: bool,
        at: Instant,
    },
    /// The reader may have been busy when it came.
    Content(Vec<u8>, Instant),
}

/// `None` is the end of a complete response.
type Step = Result<Option<Part>, Trouble>;

impl Client {
    /// Only a test double may do without HTTPS.
    pub fn new(https_only: bool) -> Self {
        Self { idle: Arc::default(), https_only, is_direct: false }
    }

    /// For public files. Goes to no proxy, whatever the environment says. An address there can come with a password.
    pub fn direct(https_only: bool) -> Self {
        Self { is_direct: true, ..Self::new(https_only) }
    }

    fn settings(&self) -> ConfigBuilder<AgentScope> {
        match settings(self.https_only) {
            settings if self.is_direct => settings.proxy(None).timeout_per_read(Some(LONGEST_STALL)),
            settings => settings,
        }
    }

    pub fn send(&self, request: Request<'_>, deadline: Option<Instant>, cancel: &Cancel) -> Result<Response, Trouble> {
        self.ask(request, false, deadline, cancel)
    }

    /// The same without the content, for somebody who wants to know how large that is.
    pub fn head(&self, url: &str, deadline: Option<Instant>, cancel: &Cancel) -> Result<Response, Trouble> {
        self.ask(Request { url, bearer: None, headers: &[], body: None }, true, deadline, cancel)
    }

    fn ask(
        &self,
        request: Request<'_>,
        is_head: bool,
        deadline: Option<Instant>,
        cancel: &Cancel,
    ) -> Result<Response, Trouble> {
        let begun = Instant::now();
        let left = deadline.map(|deadline| deadline.saturating_duration_since(begun));
        if cancel.tripped() {
            return Err(Trouble::Stopped);
        }
        if left.is_some_and(|left| left.is_zero()) {
            return Err(Trouble::TooLate);
        }
        let mut head = ureq::http::Request::builder().uri(request.url);
        if is_head {
            head = head.method("HEAD");
        }
        if let Some(bearer) = request.bearer {
            let mut value = HeaderValue::try_from(format!("Bearer {bearer}")).map_err(|_| Trouble::Unreachable)?;
            value.set_sensitive(true);
            head = head.header(header::AUTHORIZATION, value);
        }
        for (name, value) in request.headers {
            head = head.header(*name, *value);
        }
        if let Some((kind, content)) = &request.body {
            head =
                head.method("POST").header(header::CONTENT_TYPE, *kind).header(header::CONTENT_LENGTH, content.len());
        }
        let content = request.body.map(|(_, content)| content);
        let sent = content.as_ref().map_or(0, |content| content.len() as u64);

        let agent = lock(&self.idle).pop().unwrap_or_else(|| self.settings().build().into());
        let (tell, steps) = sync_channel(1);
        let mut exchange = Exchange::new(agent.clone(), steps, tell.clone(), self.idle.clone(), cancel);
        let work = move || End::of(tell, |tell| carry_out(&agent, head, content, left, tell));
        std::thread::Builder::new().spawn(work).map_err(|_| Trouble::Unreachable)?;
        match exchange.next()? {
            Some(Part::Head { status, id, has_name, retry_after, length, location, is_framed, at }) => {
                let head = at.duration_since(begun);
                let named = if id.is_some() { "known" } else { "withheld" };
                let (begun_at, named) = (Some(begun), has_name.then_some(named));
                let course = Course {
                    begun: begun_at,
                    sent,
                    head: Some(head),
                    silence: head,
                    id: named,
                    status: Some(status),
                    ..Course::default()
                };
                Ok(Response { status, course, begun, id, retry_after, length, location, is_framed, exchange })
            }
            _ => Err(Trouble::Broken),
        }
    }
}

/// Runs on the thread of the request.
fn carry_out(
    agent: &Agent,
    head: ureq::http::request::Builder,
    content: Option<Vec<u8>>,
    left: Option<Duration>,
    tell: &SyncSender<Step>,
) -> Step {
    let (sent, has_content) = (Rc::new(Cell::new(false)), content.is_some());
    let upload = content.map(|content| Upload { content: Cursor::new(content), sent: sent.clone() });
    let request = head.body(upload.map_or_else(SendBody::none, SendBody::from_owned_reader));
    let request = request.map_err(|_| Trouble::Unreachable)?;
    let request = agent.configure_request(request).timeout_global(left).build();
    let (begun, config) = (Instant::now(), agent.config());
    let limits = (config.timeout_per_read(), config.timeout_per_write());
    let is_due = |error: &ureq::Error, since: Instant| is_due(error, (left, begun.elapsed()), limits, since.elapsed());
    let answer =
        agent.run(request).map_err(|error| trouble(&error, has_content.then(|| sent.get()), is_due(&error, begun)))?;
    let (head, body) = answer.into_parts();
    let retry_after = text(&head.headers, "retry-after").and_then(|seconds| seconds.parse().ok());
    let retry_after = retry_after.filter(|seconds| *seconds <= LONGEST_PAUSE);
    const NAMES: [&str; 2] = ["x-request-id", "request-id"];
    let id = NAMES.into_iter().filter_map(|name| text(&head.headers, name)).find(|id| is_request_id(id));
    let id = id.map(str::to_owned);
    let has_name = NAMES.iter().any(|name| head.headers.contains_key(*name));
    let length = text(&head.headers, "content-length").and_then(|length| length.parse().ok());
    let location = text(&head.headers, "location").map(str::to_owned);
    let is_framed =
        [header::CONTENT_LENGTH, header::TRANSFER_ENCODING].iter().any(|name| head.headers.contains_key(name));
    let (status, at) = (head.status.as_u16(), Instant::now());
    let mut part = Part::Head { status, id, has_name, retry_after, length, location, is_framed, at };
    let (mut body, mut buffer) = (body.into_reader(), vec![0; CHUNK_BYTES]);
    // This fails once nobody wants the rest any more.
    while tell.send(Ok(Some(part))).is_ok() {
        let since = Instant::now();
        match body.read(&mut buffer).map_err(ureq::Error::from) {
            Ok(0) => break,
            Ok(count) => part = Part::Content(buffer[..count].to_vec(), Instant::now()),
            Err(error) => return Err(trouble(&error, Some(true), is_due(&error, since))),
        }
    }
    Ok(None)
}

/// Tells the reader how the thread of a request has ended, even if it panicked.
struct End {
    tell: SyncSender<Step>,
    step: Step,
}

impl End {
    fn of(tell: SyncSender<Step>, work: impl FnOnce(&SyncSender<Step>) -> Step) {
        let mut end = Self { tell, step: Err(Trouble::Broken) };
        end.step = work(&end.tell);
    }
}

impl Drop for End {
    fn drop(&mut self) {
        let _ = self.tell.send(std::mem::replace(&mut self.step, Ok(None)));
    }
}

fn settings(https_only: bool) -> ConfigBuilder<AgentScope> {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()));
    let settings = Agent::config_builder()
        .tls_config(tls.build())
        .https_only(https_only)
        .http_status_as_error(false)
        .max_redirects(0)
        .user_agent(USER_AGENT)
        .timeout_resolve(Some(Duration::from_secs(10)))
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_per_read(Some(LONGEST_SILENCE))
        .timeout_per_write(Some(LONGEST_STALL))
        .input_buffer_size(16 * 1024)
        .output_buffer_size(16 * 1024);
    if https_only { settings } else { settings.proxy(None) }
}

/// Whether a limit of Lemma is really over. When a system gives up a peer that no longer answers, the library reports the
/// limit that would have come next. `waited` is how long this read or write has taken, or all of it if nobody knows.
fn is_due(
    error: &ureq::Error,
    (left, passed): (Option<Duration>, Duration),
    (read, write): (Option<Duration>, Option<Duration>),
    waited: Duration,
) -> bool {
    /// Timers are not exact.
    const EARLY: Duration = Duration::from_millis(100);
    let is_over = |limit: Option<Duration>, time: Duration| limit.is_some_and(|limit| time + EARLY >= limit);
    match error {
        ureq::Error::Timeout(Timeout::Global) => is_over(left, passed),
        ureq::Error::Timeout(Timeout::PerRead) => is_over(read, waited),
        ureq::Error::Timeout(Timeout::PerWrite) => is_over(write, waited),
        _ => true,
    }
}

/// What has gone wrong. `sent` tells whether the content had begun to leave. Without any, only the error can tell.
fn trouble(error: &ureq::Error, sent: Option<bool>, is_due: bool) -> Trouble {
    match error {
        ureq::Error::Timeout(Timeout::Global) if is_due && sent == Some(false) => Trouble::TooLate,
        ureq::Error::Timeout(Timeout::Global) if is_due => Trouble::Late,
        ureq::Error::Timeout(Timeout::PerRead | Timeout::PerWrite) if is_due && sent != Some(false) => Trouble::Silent,
        _ if sent == Some(true) => Trouble::Broken,
        ureq::Error::Rustls(_) | ureq::Error::Tls(_) => Trouble::Untrusted,
        ureq::Error::Io(error) if error.get_ref().is_some_and(|inner| inner.is::<rustls::Error>()) => {
            Trouble::Untrusted
        }
        _ if sent == Some(false) || comes_before_a_connection(error) => Trouble::Unreachable,
        _ => Trouble::Broken,
    }
}

/// Whether nothing can fail like this once the connection stands.
fn comes_before_a_connection(error: &ureq::Error) -> bool {
    use ureq::Error;
    match error {
        Error::BadUri(_) | Error::RequireHttpsOnly(_) | Error::TlsRequired | Error::InvalidProxyUrl => true,
        Error::HostNotFound | Error::ConnectionFailed | Error::ConnectProxyFailed(_) => true,
        Error::Timeout(phase) => matches!(phase, Timeout::Resolve | Timeout::Connect),
        Error::Io(error) => matches!(
            error.kind(),
            ErrorKind::ConnectionRefused
                | ErrorKind::HostUnreachable
                | ErrorKind::NetworkUnreachable
                | ErrorKind::NetworkDown
                | ErrorKind::AddrNotAvailable
                // This is how a firewall on this computer says no.
                | ErrorKind::PermissionDenied
        ),
        _ => false,
    }
}

/// Notes when the first byte of the content is handed over. Before that, the server cannot have accepted anything.
struct Upload {
    content: Cursor<Vec<u8>>,
    sent: Rc<Cell<bool>>,
}

impl Read for Upload {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.sent.set(true);
        self.content.read(buffer)
    }
}

/// The reader's side of a request.
struct Exchange {
    steps: Receiver<Step>,
    is_complete: bool,
    agent: Agent,
    idle: Arc<Mutex<Vec<Agent>>>,
    cancel: Cancel,
    waker: Option<OnTrip>,
}

impl Exchange {
    fn new(
        agent: Agent,
        steps: Receiver<Step>,
        tell: SyncSender<Step>,
        idle: Arc<Mutex<Vec<Agent>>>,
        cancel: &Cancel,
    ) -> Self {
        // If there is no room, the reader has something to take and does not wait.
        let waker = cancel.on_trip(move || drop(tell.try_send(Err(Trouble::Stopped))));
        Self { steps, is_complete: false, agent, idle, cancel: cancel.clone(), waker: Some(waker) }
    }

    fn next(&mut self) -> Step {
        if self.is_complete {
            return Ok(None);
        }
        if self.cancel.tripped() {
            return Err(Trouble::Stopped);
        }
        let step = self.steps.recv().unwrap_or(Err(Trouble::Broken));
        self.note(&step);
        step
    }

    fn note(&mut self, step: &Step) {
        if !matches!(step, Ok(Some(_))) {
            self.is_complete = step.is_ok();
            // Nothing follows. As long as the waker has a sender, waiting for more would never end.
            self.waker = None;
        }
    }
}

impl Drop for Exchange {
    /// Keeps the connection of a complete response and closes any other.
    fn drop(&mut self) {
        let mut idle = lock(&self.idle);
        if self.is_complete && idle.len() < IDLE_AGENTS {
            idle.push(self.agent.clone());
        } else {
            self.agent.clone().shutdown();
        }
    }
}

impl Response {
    /// The next piece of the content, or `None` at the end.
    pub fn chunk(&mut self) -> Result<Option<Vec<u8>>, Trouble> {
        let since = Instant::now();
        let part = self.exchange.next();
        // A reader who was busy in between has not waited.
        self.course.silence = self.course.silence.max(since.elapsed());
        match part? {
            Some(Part::Content(chunk, at)) => {
                self.course.data = Some(at.duration_since(self.begun));
                self.course.first_data = self.course.first_data.or(self.course.data);
                Ok(Some(chunk))
            }
            _ => Ok(None),
        }
    }

    pub fn bytes(mut self, limit: usize) -> Result<Vec<u8>, Trouble> {
        self.rest(limit)
    }

    /// The same for somebody who still wants to know when all of it came.
    pub fn rest(&mut self, limit: usize) -> Result<Vec<u8>, Trouble> {
        let mut content = Vec::new();
        while let Some(chunk) = self.chunk()? {
            if content.len() + chunk.len() > limit {
                return Err(Trouble::TooLarge);
            }
            content.extend_from_slice(&chunk);
        }
        Ok(content)
    }

    /// What it means that nothing more comes although something is missing.
    pub fn end(&self) -> Trouble {
        if self.is_framed { Trouble::Ended } else { Trouble::Broken }
    }

    /// Waits a moment for the end of a response whose content is complete, so that the next request can use its
    /// connection.
    pub fn recycle(mut self) {
        let latest = Instant::now() + LAST_BYTES;
        while let Ok(step) = self.exchange.steps.recv_timeout(latest.saturating_duration_since(Instant::now())) {
            self.exchange.note(&step);
            if !matches!(step, Ok(Some(_))) {
                break;
            }
        }
    }
}

fn text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

/// Whether a name has no character that could upset a terminal, an address or a file. It can still be a secret, so this
/// is not enough for something that only a failure brings up.
pub fn is_harmless(text: &str) -> bool {
    (1..=100).contains(&text.len())
        && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.:[]".contains(&byte))
}

/// Whether somebody seems to have put a key where a name belongs. It can come with quotes or the name of a variable.
pub fn has_key(text: &str) -> bool {
    let is_part = |letter: char| letter.is_ascii_alphanumeric() || "-_".contains(letter);
    text.split(|letter| !is_part(letter)).any(|part| part.starts_with("sk-"))
}

/// The forms in which providers name a request: `req_` with 32 hexadecimal digits or with 24 letters and digits that begin
/// with 01, or a UUID. Anything else could be a text that a proxy or an error has put there.
fn is_request_id(text: &str) -> bool {
    let is_hex = |part: &str| part.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    match text.strip_prefix("req_") {
        Some(number) if number.starts_with("01") && number.len() == 24 => {
            number.bytes().all(|byte| byte.is_ascii_alphanumeric())
        }
        Some(number) => number.len() == 32 && is_hex(number),
        None => text.split('-').map(str::len).eq([8, 4, 4, 4, 12]) && text.split('-').all(is_hex),
    }
}

/// How long a test waits for something that has to happen.
#[cfg(test)]
const PATIENCE: Duration = Duration::from_secs(30);

#[cfg(test)]
impl Client {
    /// Gives a server less time than anybody else would.
    pub fn impatient(silence: Duration) -> Self {
        let client = Self::new(false);
        lock(&client.idle).push(settings(false).timeout_per_read(Some(silence)).build().into());
        client
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::net::{TcpListener, TcpStream};
    use std::sync::mpsc::channel;

    use ureq::tls::Certificate;

    use super::*;

    const HEAD: &[u8] = b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n";

    /// Leaves one connection to `answer`, once the head of its request is here.
    fn serve(answer: impl FnOnce(TcpStream) + Send + 'static) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let (mut head, mut byte) = (Vec::new(), [0]);
            while !head.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                head.extend(byte);
            }
            answer(stream);
        });
        url
    }

    fn post(url: &str, bytes: usize) -> Request<'_> {
        Request { url, bearer: None, headers: &[], body: Some(("text/plain", vec![b'x'; bytes])) }
    }

    /// How a response ends, and how many bytes of it have come.
    fn drain(response: &mut Response) -> (usize, Result<(), Trouble>) {
        let mut bytes = 0;
        loop {
            match response.chunk() {
                Ok(Some(piece)) => bytes += piece.len(),
                Ok(None) => return (bytes, Ok(())),
                Err(trouble) => return (bytes, Err(trouble)),
            }
        }
    }

    /// What counts is how long a server says nothing at all, and not how long its response takes.
    #[test]
    fn a_silence_begins_with_the_last_data() {
        const LIMIT: Duration = Duration::from_millis(1_000);
        let url = serve(|mut stream| {
            stream.write_all(HEAD).unwrap();
            for _ in 0..12 {
                std::thread::sleep(LIMIT / 8);
                stream.write_all(b"2\r\n:\n\r\n").unwrap();
            }
            // The client leaves first.
            let _ = stream.read_to_end(&mut Vec::new());
        });
        let mut response = Client::impatient(LIMIT).send(post(&url, 1), None, &Cancel::default()).unwrap();
        assert_eq!(drain(&mut response), (24, Err(Trouble::Silent)));
        let Course { sent, head, data, silence, .. } = response.course;
        assert!(sent == 1 && head.unwrap() < data.unwrap());
        // The clock of the request can be a little ahead of the reader's.
        assert!(data.unwrap() > LIMIT && silence > LIMIT / 2, "{:?}", response.course);
        // A server that takes the request and never begins to answer is no different.
        let url = serve(|mut stream| drop(stream.read_to_end(&mut Vec::new())));
        let client = Client::impatient(LIMIT / 10);
        assert_eq!(client.send(post(&url, 1), None, &Cancel::default()).err(), Some(Trouble::Silent));
    }

    #[test]
    fn whoever_ends_a_response_early_is_known() {
        let ends = |answer: fn(TcpStream), bytes| {
            let url = serve(answer);
            Client::new(false)
                .send(post(&url, bytes), None, &Cancel::default())
                .and_then(|mut response| drain(&mut response).1)
        };
        let whole = |mut stream: TcpStream| {
            stream.read_exact(&mut [0]).unwrap();
            stream.write_all(&[HEAD, b"1\r\nx\r\n0\r\n\r\n"].concat()).unwrap();
        };
        // Between two pieces, and in the middle of one.
        let cut = |mut stream: TcpStream| {
            stream.read_exact(&mut [0]).unwrap();
            stream.write_all(&[HEAD, b"1\r\nx\r\n"].concat()).unwrap();
        };
        let torn = |mut stream: TcpStream| {
            stream.read_exact(&mut [0]).unwrap();
            stream.write_all(&[HEAD, b"5\r\nhal"].concat()).unwrap();
        };
        let silent = |mut stream: TcpStream| stream.read_exact(&mut [0]).unwrap();
        assert_eq!(ends(whole, 1), Ok(()));
        assert_eq!([ends(cut, 1), ends(torn, 1), ends(silent, 1)], [Err(Trouble::Broken); 3]);
        // Whoever leaves before everything was read resets the connection.
        assert_eq!(ends(cut, 4 << 20), Err(Trouble::Broken));
        // A proper end tells who has ended it. Without a length nobody knows whether it was one.
        let bare = |mut stream: TcpStream| {
            stream.read_exact(&mut [0]).unwrap();
            stream.write_all(b"HTTP/1.1 200 OK\r\n\r\nhalf").unwrap();
        };
        let sized = |mut stream: TcpStream| {
            stream.read_exact(&mut [0]).unwrap();
            stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 4\r\n\r\nhalf").unwrap();
        };
        for (answer, end) in
            [(whole as fn(TcpStream), Trouble::Ended), (sized, Trouble::Ended), (bare, Trouble::Broken)]
        {
            let url = serve(answer);
            let mut response = Client::new(false).send(post(&url, 1), None, &Cancel::default()).unwrap();
            assert_eq!((drain(&mut response).1, response.end()), (Ok(()), end));
        }
    }

    /// A system gives up a dead connection long before ten minutes are over. That is neither a silence nor the end of
    /// the time that a run has.
    #[test]
    fn only_a_limit_that_is_over_has_ended_anything() {
        let seconds = Duration::from_secs;
        let limits = (Some(seconds(600)), Some(seconds(60)));
        let cases = [
            (Timeout::Global, Some(seconds(900)), 900, 300, Trouble::Late),
            (Timeout::Global, Some(seconds(900)), 321, 21, Trouble::Broken),
            (Timeout::PerRead, None, 900, 600, Trouble::Silent),
            (Timeout::PerRead, None, 900, 21, Trouble::Broken),
            (Timeout::PerWrite, None, 60, 60, Trouble::Silent),
            (Timeout::PerWrite, None, 21, 21, Trouble::Broken),
        ];
        for (timeout, left, passed, waited, expected) in cases {
            let error = ureq::Error::Timeout(timeout);
            let is_due = is_due(&error, (left, seconds(passed)), limits, seconds(waited));
            assert_eq!(trouble(&error, Some(true), is_due), expected, "{error} after {waited} of {passed}");
        }
        // Nothing has left by then, and nothing will.
        assert_eq!(trouble(&ureq::Error::Timeout(Timeout::Global), Some(false), true), Trouble::TooLate);
    }

    /// In real runs all words came at once in the last moment. Nothing on this side of the connection holds them back.
    #[test]
    fn every_piece_is_handed_over_as_soon_as_it_is_here() {
        let listener = TcpListener::bind("localhost:0").unwrap();
        let url = format!("https://localhost:{}", listener.local_addr().unwrap().port());
        let (certificate, config) = tls::identity("localhost");
        let (seen, wait) = channel();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut session = rustls::ServerConnection::new(Arc::new(config)).unwrap();
            let mut stream = rustls::Stream::new(&mut session, &mut stream);
            let (mut request, mut byte) = (Vec::new(), [0]);
            while !request.ends_with(b"\r\n\r\nx") {
                stream.read_exact(&mut byte).unwrap();
                request.extend(byte);
            }
            stream.write_all(HEAD).unwrap();
            for piece in 0..5 {
                // The next one only leaves once this one was seen.
                stream.write_all(format!("9\r\ndata: {piece}\n\n\r\n").as_bytes()).unwrap();
                assert_eq!(wait.recv_timeout(PATIENCE), Ok(piece));
            }
            stream.write_all(b"0\r\n\r\n").unwrap();
        });
        let client = Client::new(true);
        let trusted = RootCerts::new_with_certs(&[Certificate::from_der(&certificate).to_owned()]);
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(trusted)
            .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()));
        lock(&client.idle).push(settings(true).tls_config(tls.build()).proxy(None).build().into());
        let mut response = client.send(post(&url, 1), None, &Cancel::default()).unwrap();
        for piece in 0..5 {
            assert_eq!(response.chunk().unwrap().unwrap(), format!("data: {piece}\n\n").as_bytes());
            seen.send(piece).unwrap();
        }
        assert_eq!(response.chunk(), Ok(None));
        server.join().unwrap();
    }

    #[test]
    fn only_the_name_of_a_request_is_taken_for_one() {
        assert!(is_request_id("req_0123456789abcdef0123456789abcdef"));
        assert!(is_request_id("123e4567-e89b-12d3-a456-426614174000"));
        for text in [
            "",
            "req_",
            "req_secret",
            "req_0123456789abcdef0123456789abcde",
            "req_0123456789abcdef0123456789abcdefa",
            "req_0123456789abcdef0123456789abcdeg",
            "0123456789abcdef0123456789abcdef",
            "123e4567-e89b-12d3-a456-42661417400g",
            "123e4567-e89b-12d3-a456",
            "sk-synthetic",
        ] {
            assert!(!is_request_id(text), "{text}");
        }
    }

    #[test]
    fn a_reader_hears_about_a_thread_that_panicked() {
        let (cancel, (tell, steps)) = (Cancel::default(), sync_channel(1));
        let agent = settings(false).build().into();
        let mut exchange = Exchange::new(agent, steps, tell.clone(), Arc::default(), &cancel);
        let thread = std::thread::spawn(move || End::of(tell, |_| std::panic::resume_unwind(Box::new(()))));
        // The second question must not wait either, although the waker could still send something.
        assert!(matches!(exchange.next(), Err(Trouble::Broken)));
        assert!(matches!(exchange.next(), Err(Trouble::Broken)));
        assert!(thread.join().is_err());
        drop(exchange);
        cancel.trip();
    }

    #[test]
    fn no_step_of_a_request_waits_forever() {
        let config = settings(true).build();
        let steps = config.timeouts();
        for limit in [steps.resolve, steps.connect, config.timeout_per_write(), config.timeout_per_read()] {
            assert!(limit.is_some_and(|limit| limit <= LONGEST_SILENCE), "{limit:?}");
        }
        // Nobody has to think before the next part of a file.
        assert_eq!(Client::direct(true).settings().build().timeout_per_read(), Some(LONGEST_STALL));
    }

    #[test]
    fn an_upload_that_gets_nowhere_is_given_up() {
        // Connections stand as soon as they are asked for. Nobody ever reads from this one.
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (client, url) = (Client::new(false), format!("http://{}", socket.local_addr().unwrap()));
        lock(&client.idle).push(settings(false).timeout_per_write(Some(LAST_BYTES)).build().into());
        let request =
            Request { url: &url, bearer: None, headers: &[], body: Some(("text/plain", vec![b'x'; 32 << 20])) };
        assert_eq!(client.send(request, None, &Cancel::default()).err(), Some(Trouble::Silent));
    }

    #[test]
    fn a_request_without_content_counts_as_sent_unless_the_error_says_otherwise() {
        use ureq::Error::{ConnectProxyFailed, HostNotFound, Io, RequireHttpsOnly, Timeout as Time};
        let early = [ErrorKind::ConnectionRefused, ErrorKind::NetworkUnreachable, ErrorKind::PermissionDenied];
        let late = [
            (Io(ErrorKind::ConnectionReset.into()), Trouble::Broken),
            (Io(ErrorKind::TimedOut.into()), Trouble::Broken),
            (Io(ErrorKind::UnexpectedEof.into()), Trouble::Broken),
            (Time(Timeout::PerRead), Trouble::Silent),
            (Time(Timeout::PerWrite), Trouble::Silent),
        ];
        let early = early.map(|kind| Io(kind.into()));
        let others = [Time(Timeout::Resolve), Time(Timeout::Connect), HostNotFound, ConnectProxyFailed(String::new())];
        for error in early.into_iter().chain(others).chain([RequireHttpsOnly(String::new())]) {
            assert_eq!(trouble(&error, None, true), Trouble::Unreachable, "{error}");
        }
        for (error, expected) in late {
            assert_eq!([None, Some(true)].map(|sent| trouble(&error, sent, true)), [expected; 2], "{error}");
            // With content it is known.
            assert_eq!(trouble(&error, Some(false), true), Trouble::Unreachable, "{error}");
        }
        let certificate = rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer);
        let certificate = Io(io::Error::new(ErrorKind::InvalidData, certificate));
        for (sent, expected) in
            [(None, Trouble::Untrusted), (Some(false), Trouble::Untrusted), (Some(true), Trouble::Broken)]
        {
            assert_eq!(trouble(&certificate, sent, true), expected);
        }
    }
}
