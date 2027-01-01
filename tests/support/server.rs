//! A small HTTP server on a loopback port. The test answers every request itself and can hold any of them.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use serde_json::Value;

use super::PATIENCE;

/// What a real server calls a request.
pub const REQUEST_ID: &str = "req_0123456789abcdef0123456789abcdef";

pub struct Server {
    address: SocketAddr,
    received: Arc<Mutex<Vec<Received>>>,
    connections: Arc<AtomicU32>,
}

#[derive(Clone, Debug)]
pub struct Received {
    pub method: String,
    pub path: String,
    /// Names are in lower case.
    pub headers: HashMap<String, String>,
    pub body: String,
}

impl Received {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|error| panic!("{error}: {}", self.body))
    }

    pub fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", String::as_str)
    }
}

pub struct Reply<'a> {
    stream: &'a mut TcpStream,
    open: bool,
    failed: bool,
}

impl Server {
    pub fn start(answer: impl Fn(&Received, &mut Reply) + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (received, connections) = (Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicU32::new(0)));
        let (log, count, answer) = (received.clone(), connections.clone(), Arc::new(answer));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                count.fetch_add(1, Ordering::SeqCst);
                let (log, answer) = (log.clone(), answer.clone());
                std::thread::spawn(move || serve(stream.unwrap(), &log, &*answer));
            }
        });
        Self { address, received, connections }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    pub fn received(&self) -> Vec<Received> {
        self.received.lock().unwrap().clone()
    }

    /// The requests for one path.
    pub fn requests(&self, path: &str) -> Vec<Received> {
        self.received().into_iter().filter(|request| request.path.split('?').next() == Some(path)).collect()
    }

    pub fn connections(&self) -> u32 {
        self.connections.load(Ordering::SeqCst)
    }
}

fn serve(mut stream: TcpStream, log: &Mutex<Vec<Received>>, answer: &(dyn Fn(&Received, &mut Reply) + Send + Sync)) {
    stream.set_nodelay(true).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    while let Some(request) = read_request(&mut reader) {
        log.lock().unwrap().push(request.clone());
        let mut reply = Reply { stream: &mut stream, open: true, failed: false };
        answer(&request, &mut reply);
        if !reply.open || reply.failed {
            return;
        }
    }
}

fn read_request(reader: &mut impl BufRead) -> Option<Received> {
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None;
    }
    let mut words = line.split_whitespace();
    let (method, path) = (words.next()?.to_owned(), words.next()?.to_owned());
    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let Some((name, value)) = line.trim_end().split_once(':') else { break };
        headers.insert(name.to_lowercase(), value.trim().to_owned());
    }
    let length = headers.get("content-length").map_or(0, |length| length.parse().unwrap());
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some(Received { method, path, headers, body: String::from_utf8(body).unwrap() })
}

impl Reply<'_> {
    pub fn full(&mut self, status: u16, headers: &[(&str, &str)], body: &str) {
        let mut head = format!("HTTP/1.1 {status} Scripted\r\ncontent-length: {}\r\n", body.len());
        for (name, value) in headers {
            head += &format!("{name}: {value}\r\n");
        }
        self.write(format!("{head}\r\n{body}").as_bytes());
    }

    /// Announces more than there is and hangs up.
    pub fn cut(&mut self, status: u16, body: &str) {
        let head = format!("HTTP/1.1 {status} Scripted\r\ncontent-length: {}\r\n\r\n", body.len() + 100);
        self.write(format!("{head}{body}").as_bytes());
        self.hang_up();
    }

    /// Announces so many bytes and sends these. [`Self::more`] sends the rest.
    pub fn file(&mut self, all: usize, bytes: &[u8]) {
        self.write(format!("HTTP/1.1 200 Scripted\r\ncontent-length: {all}\r\n\r\n").as_bytes());
        self.write(bytes);
    }

    /// The rest of a file, for somebody who has the beginning.
    pub fn rest(&mut self, all: usize, bytes: &[u8]) {
        self.write(format!("HTTP/1.1 206 Scripted\r\ncontent-length: {all}\r\n\r\n").as_bytes());
        self.write(bytes);
    }

    pub fn more(&mut self, bytes: &[u8]) {
        self.write(bytes);
    }

    pub fn json(&mut self, status: u16, body: &Value) {
        self.full(status, &[("content-type", "application/json")], &body.to_string());
    }

    /// Starts a stream of events. [`Reply::end`] completes it.
    pub fn stream(&mut self) {
        self.stream_as(REQUEST_ID);
    }

    /// Starts a stream whose request has this name.
    pub fn stream_as(&mut self, id: &str) {
        self.write(format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nx-request-id: {id}\r\n").as_bytes());
        self.write(b"transfer-encoding: chunked\r\n\r\n");
    }

    pub fn event(&mut self, event: &Value) {
        let name = event["type"].as_str().unwrap_or("message");
        self.chunk(format!("event: {name}\ndata: {event}\n\n").as_bytes());
    }

    pub fn chunk(&mut self, bytes: &[u8]) {
        self.write(&[format!("{:x}\r\n", bytes.len()).as_bytes(), bytes, b"\r\n"].concat());
    }

    pub fn end(&mut self) {
        self.write(b"0\r\n\r\n");
    }

    pub fn hang_up(&mut self) {
        self.open = false;
        let _ = self.stream.shutdown(Shutdown::Both);
    }

    /// Waits until the client has closed the connection.
    pub fn closed_by_client(&mut self) -> bool {
        self.open = false;
        self.stream.set_read_timeout(Some(PATIENCE)).unwrap();
        match self.stream.read(&mut [0]) {
            Ok(count) => count == 0,
            Err(error) => !matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut),
        }
    }

    /// Whether the client left before everything was sent, which it may do at any time.
    pub fn failed(&self) -> bool {
        self.failed
    }

    fn write(&mut self, bytes: &[u8]) {
        self.failed |= self.stream.write_all(bytes).and_then(|()| self.stream.flush()).is_err();
    }
}

/// A point at which the server waits for the test.
#[derive(Default)]
pub struct Gate {
    state: Mutex<Passages>,
    changed: Condvar,
}

#[derive(Default)]
struct Passages {
    arrived: u32,
    allowed: u32,
    /// Somebody went on without being allowed to, because the test took too long.
    expired: bool,
}

impl Gate {
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// Called by the server.
    pub fn hold(&self) {
        let mut state = self.state.lock().unwrap();
        state.arrived += 1;
        let place = state.arrived;
        self.changed.notify_all();
        let (mut state, wait) =
            self.changed.wait_timeout_while(state, PATIENCE, |state| state.allowed < place).unwrap();
        state.expired |= wait.timed_out();
    }

    /// Waits until this many requests have arrived in total.
    pub fn reached(&self, arrivals: u32) {
        let state = self.state.lock().unwrap();
        let wait = self.changed.wait_timeout_while(state, PATIENCE, |state| state.arrived < arrivals).unwrap();
        assert!(!wait.1.timed_out(), "the request never got here");
    }

    /// Lets one more request go on.
    pub fn open(&self) {
        let mut state = self.state.lock().unwrap();
        assert!(!state.expired, "what was tested only happened once the server had moved on by itself");
        state.allowed += 1;
        self.changed.notify_all();
    }
}
