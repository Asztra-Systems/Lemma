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

const USER_AGENT: &str = concat!("lemma/", env!("CARGO_PKG_VERSION"));
/// A model that thinks hard may be silent for minutes.
const LONGEST_SILENCE: Duration = Duration::from_secs(600);
/// How long a server may refuse to take the next few kilobytes.
const LONGEST_STALL: Duration = Duration::from_secs(60);
/// How long the end of a finished response may take before its connection is given up.
const LAST_BYTES: Duration = Duration::from_millis(100);
const CHUNK_BYTES: usize = 16 * 1024;
const IDLE_AGENTS: usize = 4;

/// Sends requests and keeps finished connections for the next ones.
pub struct Client {
    /// An agent can only be shut down as a whole, so each request in flight has one to itself.
    idle: Arc<Mutex<Vec<Agent>>>,
    https_only: bool,
}

/// A POST if it has a body, otherwise a GET.
pub struct Request<'a> {
    pub url: &'a str,
    pub bearer: Option<&'a str>,
    /// The content type and the content.
    pub body: Option<(&'static str, Vec<u8>)>,
}

/// Why there is no response, or no more of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    Stopped,
    /// The deadline has passed.
    Late,
    /// Nothing was sent.
    Unreachable,
    /// The server could not prove who it is. Nothing was sent.
    Untrusted,
    /// The connection failed after the request may have been accepted.
    Broken,
    TooLarge,
}

pub struct Response {
    pub status: u16,
    /// The server's name for this request.
    pub id: Option<String>,
    /// Seconds to wait before asking again.
    pub retry_after: Option<u64>,
    exchange: Exchange,
}

/// What the thread of a request hands over.
enum Part {
    Head { status: u16, id: Option<String>, retry_after: Option<u64> },
    Content(Vec<u8>),
}

/// `None` is the end of a complete response.
type Step = Result<Option<Part>, Trouble>;

impl Client {
    /// Only a test double may do without HTTPS.
    pub fn new(https_only: bool) -> Self {
        Self { idle: Arc::default(), https_only }
    }

    pub fn send(&self, request: Request<'_>, deadline: Option<Instant>, cancel: &Cancel) -> Result<Response, Trouble> {
        let left = deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
        if cancel.tripped() {
            return Err(Trouble::Stopped);
        }
        if left.is_some_and(|left| left.is_zero()) {
            return Err(Trouble::Late);
        }
        let mut head = ureq::http::Request::builder().uri(request.url);
        if let Some(bearer) = request.bearer {
            let mut value = HeaderValue::try_from(format!("Bearer {bearer}")).map_err(|_| Trouble::Unreachable)?;
            value.set_sensitive(true);
            head = head.header(header::AUTHORIZATION, value);
        }
        if let Some((kind, content)) = &request.body {
            head =
                head.method("POST").header(header::CONTENT_TYPE, *kind).header(header::CONTENT_LENGTH, content.len());
        }
        let content = request.body.map(|(_, content)| content);

        let agent = lock(&self.idle).pop().unwrap_or_else(|| settings(self.https_only).build().into());
        let (tell, steps) = sync_channel(1);
        let mut exchange = Exchange::new(agent.clone(), steps, tell.clone(), self.idle.clone(), cancel);
        let work = move || End::of(tell, |tell| carry_out(&agent, head, content, left, tell));
        std::thread::Builder::new().spawn(work).map_err(|_| Trouble::Unreachable)?;
        match exchange.next()? {
            Some(Part::Head { status, id, retry_after }) => Ok(Response { status, id, retry_after, exchange }),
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
    let answer = agent.run(request).map_err(|error| trouble(&error, has_content.then(|| sent.get())))?;
    let (head, body) = answer.into_parts();
    let retry_after = text(&head.headers, "retry-after").and_then(|seconds| seconds.parse().ok());
    let id = text(&head.headers, "x-request-id").filter(|id| is_harmless(id)).map(str::to_owned);
    let mut part = Part::Head { status: head.status.as_u16(), id, retry_after };
    let (mut body, mut buffer) = (body.into_reader(), vec![0; CHUNK_BYTES]);
    // This fails once nobody wants the rest any more.
    while tell.send(Ok(Some(part))).is_ok() {
        match body.read(&mut buffer).map_err(|error| trouble(&error.into(), Some(true)))? {
            0 => break,
            count => part = Part::Content(buffer[..count].to_vec()),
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

/// What has gone wrong. `sent` tells whether the content had begun to leave. Without any, only the error can tell.
fn trouble(error: &ureq::Error, sent: Option<bool>) -> Trouble {
    match error {
        ureq::Error::Timeout(Timeout::Global) => Trouble::Late,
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
        match self.exchange.next()? {
            Some(Part::Content(chunk)) => Ok(Some(chunk)),
            _ => Ok(None),
        }
    }

    pub fn bytes(mut self, limit: usize) -> Result<Vec<u8>, Trouble> {
        let mut content = Vec::new();
        while let Some(chunk) = self.chunk()? {
            if content.len() + chunk.len() > limit {
                return Err(Trouble::TooLarge);
            }
            content.extend_from_slice(&chunk);
        }
        Ok(content)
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

/// Whether a name or code from a server can be shown as it is.
pub fn is_harmless(text: &str) -> bool {
    (1..=100).contains(&text.len())
        && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.:[]".contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    }

    #[test]
    fn an_upload_that_gets_nowhere_is_given_up() {
        // Connections stand as soon as they are asked for. Nobody ever reads from this one.
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (client, url) = (Client::new(false), format!("http://{}", socket.local_addr().unwrap()));
        lock(&client.idle).push(settings(false).timeout_per_write(Some(LAST_BYTES)).build().into());
        let request = Request { url: &url, bearer: None, body: Some(("text/plain", vec![b'x'; 32 << 20])) };
        assert_eq!(client.send(request, None, &Cancel::default()).err(), Some(Trouble::Broken));
    }

    #[test]
    fn a_request_without_content_counts_as_sent_unless_the_error_says_otherwise() {
        use ureq::Error::{ConnectProxyFailed, HostNotFound, Io, RequireHttpsOnly, Timeout as Time};
        let early = [ErrorKind::ConnectionRefused, ErrorKind::NetworkUnreachable, ErrorKind::PermissionDenied];
        let late = [ErrorKind::ConnectionReset, ErrorKind::UnexpectedEof, ErrorKind::TimedOut];
        let [early, late] = [early, late].map(|kinds| kinds.map(|kind| Io(kind.into())));
        let others = [Time(Timeout::Resolve), Time(Timeout::Connect), HostNotFound, ConnectProxyFailed(String::new())];
        for error in early.into_iter().chain(others).chain([RequireHttpsOnly(String::new())]) {
            assert_eq!(trouble(&error, None), Trouble::Unreachable, "{error}");
        }
        for error in late.into_iter().chain([Time(Timeout::PerRead), Time(Timeout::PerWrite)]) {
            assert_eq!(trouble(&error, None), Trouble::Broken, "{error}");
            // With content it is known.
            assert_eq!(trouble(&error, Some(false)), Trouble::Unreachable, "{error}");
        }
        let certificate = rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer);
        let certificate = Io(io::Error::new(ErrorKind::InvalidData, certificate));
        for (sent, expected) in
            [(None, Trouble::Untrusted), (Some(false), Trouble::Untrusted), (Some(true), Trouble::Broken)]
        {
            assert_eq!(trouble(&certificate, sent), expected);
        }
    }
}
