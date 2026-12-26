//! Waits on this computer for the browser to come back from the sign-in page.
//!
//! Any program or web page on this computer can connect here. Only a visit that repeats the secret `state` of this
//! attempt counts, everything else gets an error page and changes nothing.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use aws_lc_rs::constant_time::verify_slices_are_equal;
use percent_encoding::percent_decode_str;
use zeroize::Zeroizing;

use crate::cancel::Cancel;
use crate::http::Trouble;

const PATH: &str = "/auth/callback";
/// Cookies of every program that ever served a page from this computer come along. Browsers keep up to 180 of them with
/// up to 4 KiB each.
const LONGEST_REQUEST: usize = 1024 * 1024;
const LONGEST_VISIT: Duration = Duration::from_secs(5);
/// Browsers open spare connections, so one visitor must not keep the others waiting.
const VISITORS: usize = 16;

/// How the browser came back.
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub enum Return {
    Code {
        code: Zeroizing<String>,
        /// The registration this code belongs to, if the server names it.
        client_id: Option<String>,
    },
    /// There is no code, because somebody declined or something failed.
    Refused { denied: bool },
}

/// Closed when dropped.
pub struct Listener {
    port: u16,
    tell: mpsc::Sender<Option<Return>>,
    told: mpsc::Receiver<Option<Return>>,
    closed: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

struct Desk {
    host: String,
    state: String,
    tell: mpsc::Sender<Option<Return>>,
}

impl Listener {
    pub fn open(state: String) -> io::Result<Self> {
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = socket.local_addr()?.port();
        let (tell, told) = mpsc::channel();
        let closed = Arc::new(AtomicBool::new(false));
        let desk = Arc::new(Desk { host: format!("127.0.0.1:{port}"), state, tell: tell.clone() });
        let is_closed = closed.clone();
        let accept = move || {
            loop {
                // Whoever comes when the house is full waits for a place. Nobody may stay for long.
                while Arc::strong_count(&desk) > VISITORS && !is_closed.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(20));
                }
                let visitor = socket.accept();
                // Checked only here, so that closing always finds somebody who answers its call.
                if is_closed.load(Ordering::SeqCst) {
                    return;
                }
                match visitor {
                    Ok((stream, _)) => {
                        // Every visitor holds a reference to the desk, and so does this thread.
                        let desk = desk.clone();
                        let _ = thread::Builder::new().spawn(move || desk.receive(stream));
                    }
                    Err(_) => thread::sleep(Duration::from_millis(20)),
                }
            }
        };
        let thread = Some(thread::Builder::new().spawn(accept)?);
        Ok(Self { port, tell, told, closed, thread })
    }

    pub fn address(&self) -> String {
        format!("http://127.0.0.1:{}{PATH}", self.port)
    }

    pub fn wait(self, deadline: Instant, cancel: &Cancel) -> Result<Return, Trouble> {
        let tell = self.tell.clone();
        let _waker = cancel.on_trip(move || drop(tell.send(None)));
        match self.told.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Some(back)) => Ok(back),
            Ok(None) => Err(Trouble::Stopped),
            Err(_) => Err(Trouble::Late),
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        let Some(thread) = self.thread.take() else { return };
        // Only a visitor ends `accept`. If one came just now, nobody is left to answer this one, and Windows would
        // take two seconds to say so.
        let address = (Ipv4Addr::LOCALHOST, self.port).into();
        let is_answered = || TcpStream::connect_timeout(&address, Duration::from_millis(100)).is_ok();
        while !thread.is_finished() && !is_answered() {}
        let _ = thread.join();
    }
}

impl Desk {
    fn receive(&self, mut stream: TcpStream) {
        let Ok(head) = read_head(&mut stream) else { return };
        let answer = judge(&head, &self.host, &self.state);
        let (status, text) = match &answer {
            Ok(Return::Code { .. }) => ("200 OK", "Lemma is finishing the sign-in. You can close this tab."),
            Ok(Return::Refused { .. }) => ("200 OK", "The sign-in was not completed. You can close this tab."),
            Err(404) => ("404 Not Found", "There is nothing here."),
            Err(_) => ("400 Bad Request", "Lemma is not waiting for this sign-in. Go back to Lemma and try again."),
        };
        let page = format!(
            "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"color-scheme\" content=\"light dark\">\
             <title>Lemma</title><style>body{{font:1.1em system-ui;margin:30vh auto;text-align:center}}</style><p>{text}</p></html>"
        );
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
             Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'\r\n\
             Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\n\
             Connection: close\r\n\r\n",
            page.len()
        );
        // The page goes out first, because the listener closes as soon as the attempt is over.
        let _ = stream.write_all((head + &page).as_bytes());
        let _ = stream.shutdown(Shutdown::Write);
        if let Ok(back) = answer {
            let _ = self.tell.send(Some(back));
        }
    }
}

fn read_head(stream: &mut TcpStream) -> io::Result<String> {
    let deadline = Instant::now() + LONGEST_VISIT;
    stream.set_write_timeout(Some(LONGEST_VISIT))?;
    let (mut head, mut buffer) = (Vec::new(), [0; 4096]);
    while !head.ends_with(b"\r\n\r\n") {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || head.len() > LONGEST_REQUEST {
            return Err(io::ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(left))?;
        match stream.read(&mut buffer)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            count => head.extend_from_slice(&buffer[..count]),
        }
    }
    Ok(String::from_utf8_lossy(&head).into_owned())
}

/// What a visit means for this attempt, or the status that turns it away.
fn judge(head: &str, host: &str, state: &str) -> Result<Return, u16> {
    let mut lines = head.split("\r\n");
    let mut request = lines.next().unwrap_or_default().split(' ');
    let (Some(method), Some(target), Some(_), None) = (request.next(), request.next(), request.next(), request.next())
    else {
        return Err(400);
    };
    // Another name means that some website has pointed its own address at this computer.
    let named = lines.filter_map(|line| line.split_once(':')).filter(|(name, _)| name.eq_ignore_ascii_case("host"));
    if !named.map(|(_, value)| value.trim()).eq([host]) {
        return Err(400);
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if method != "GET" || path != PATH {
        return Err(404);
    }

    let (mut code, mut given, mut client_id, mut error) = (None, None, None, None);
    for (name, value) in query.split('&').filter_map(|pair| pair.split_once('=')) {
        let slot = match name {
            "code" => &mut code,
            "state" => &mut given,
            "client_id" => &mut client_id,
            "error" => &mut error,
            _ => continue,
        };
        let value = value.replace('+', " ");
        let value = percent_decode_str(&value).decode_utf8().map_err(|_| 400u16)?.into_owned();
        if slot.replace(value).is_some() {
            return Err(400);
        }
    }
    verify_slices_are_equal(given.unwrap_or_default().as_bytes(), state.as_bytes()).map_err(|_| 400u16)?;
    if let Some(error) = error {
        return Ok(Return::Refused { denied: error == "access_denied" });
    }
    match code {
        Some(code) if !code.is_empty() => Ok(Return::Code { code: Zeroizing::new(code), client_id }),
        _ => Err(400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::Duration;

    const PATIENCE: Duration = Duration::from_secs(30);

    fn listen() -> (Listener, String) {
        let listener = Listener::open("right".into()).unwrap();
        let address = listener.address();
        let host = address.strip_prefix("http://").unwrap().strip_suffix("/auth/callback").unwrap().to_owned();
        (listener, host)
    }

    /// Sends a raw request and returns the status code and everything after the status line.
    fn send(host: &str, request: impl AsRef<[u8]>) -> (u16, String) {
        let mut stream = TcpStream::connect(host).unwrap();
        stream.write_all(request.as_ref()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let (status, rest) = answer.split_once("\r\n").unwrap();
        (status.split(' ').nth(1).unwrap().parse().unwrap(), rest.to_owned())
    }

    fn visit(host: &str, target: &str) -> (u16, String) {
        send(host, format!("GET {target} HTTP/1.1\r\nHost: {host}\r\nAccept: */*\r\n\r\n"))
    }

    fn is_free(host: &str) -> bool {
        TcpListener::bind(host).is_ok()
    }

    fn soon() -> Instant {
        Instant::now() + PATIENCE
    }

    fn code(code: &str, client_id: Option<&str>) -> Return {
        Return::Code { code: Zeroizing::new(code.into()), client_id: client_id.map(str::to_owned) }
    }

    #[test]
    fn the_browser_comes_back_once() {
        let (listener, host) = listen();
        assert!(host.starts_with("127.0.0.1:"), "{host}");
        let (status, page) = visit(&host, "/auth/callback?code=a%2Bb+c&scope=x+y&state=right&client_id=oaiapp_1");
        assert_eq!(status, 200);
        let page = page.to_lowercase();
        for header in ["cache-control: no-store", "referrer-policy: no-referrer", "connection: close"] {
            assert!(page.contains(header), "{header} is missing in {page}");
        }
        for secret in ["a+b", "a%2bb", "oaiapp_1", "right"] {
            assert!(!page.contains(secret), "{secret} in {page}");
        }
        assert_eq!(listener.wait(soon(), &Cancel::default()), Ok(code("a+b c", Some("oaiapp_1"))));
        assert!(is_free(&host), "still listening");
    }

    #[test]
    fn only_the_right_visit_counts() {
        let (listener, host) = listen();
        let with_host = |name: &str| format!("GET /auth/callback?code=x&state=right HTTP/1.1\r\nHost: {name}\r\n\r\n");
        for (status, request) in [
            (404, format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n")),
            (404, format!("GET /favicon.ico HTTP/1.1\r\nHost: {host}\r\n\r\n")),
            (404, format!("GET /auth/callback/?code=x&state=right HTTP/1.1\r\nHost: {host}\r\n\r\n")),
            (404, format!("POST /auth/callback?code=x&state=right HTTP/1.1\r\nHost: {host}\r\n\r\n")),
            // Another site that points its own name at this computer.
            (400, with_host("evil.example")),
            (400, with_host(&host.replace("127.0.0.1", "localhost"))),
            (400, "GET /auth/callback?code=x&state=right HTTP/1.1\r\n\r\n".into()),
            (400, "nonsense\r\n\r\n".into()),
        ] {
            assert_eq!(send(&host, &request).0, status, "{request}");
        }
        for query in [
            "",
            "code=x",
            "code=x&state=",
            "code=x&state=wrong",
            "error=access_denied",
            "error=access_denied&state=wrong",
            "code=x&state=wrong&state=right",
            "code=x&code=y&state=right",
            "code=&state=right",
            "state=right",
            "code=%ff&state=right",
        ] {
            assert_eq!(visit(&host, &format!("/auth/callback?{query}")).0, 400, "{query}");
        }
        // None of that has ended the attempt.
        assert_eq!(visit(&host, "/auth/callback?state=right&code=x").0, 200);
        assert_eq!(listener.wait(soon(), &Cancel::default()), Ok(code("x", None)));
    }

    /// Browsers send them along from every page that was ever served from this computer.
    #[test]
    fn cookies_of_other_programs_do_not_matter() {
        for (count, byte) in [(1, 0xe9), (180, b'x')] {
            let (listener, host) = listen();
            let mut request =
                format!("GET /auth/callback?state=right&code=x HTTP/1.1\r\nHost: {host}\r\n").into_bytes();
            request.extend_from_slice(b"Cookie: a=b");
            for _ in 0..count {
                request.extend_from_slice(b"; c=");
                request.extend([byte; 4000]);
            }
            request.extend_from_slice(b"\r\n\r\n");
            assert_eq!(send(&host, request).0, 200);
            assert_eq!(listener.wait(soon(), &Cancel::default()), Ok(code("x", None)));
        }
    }

    #[test]
    fn a_refusal_ends_the_attempt() {
        for (error, denied) in [("access_denied", true), ("server_error", false)] {
            let (listener, host) = listen();
            let target = format!("/auth/callback?error={error}&error_description=SECRET&state=right");
            let (status, page) = visit(&host, &target);
            assert_eq!((status, page.contains("SECRET")), (200, false));
            assert_eq!(listener.wait(soon(), &Cancel::default()), Ok(Return::Refused { denied }));
        }
    }

    #[test]
    fn idle_connections_do_not_block_the_browser() {
        let (listener, host) = listen();
        // Browsers open connections before they need them.
        let idle: Vec<_> = (0..4).map(|_| TcpStream::connect(&host).unwrap()).collect();
        let mut slow = TcpStream::connect(&host).unwrap();
        slow.write_all(b"GET /auth/callb").unwrap();
        let started = Instant::now();
        assert_eq!(visit(&host, "/auth/callback?state=right&code=x").0, 200);
        assert!(started.elapsed() < LONGEST_VISIT, "the browser had to wait");
        assert_eq!(listener.wait(soon(), &Cancel::default()), Ok(code("x", None)));
        assert!(is_free(&host), "still listening");
        drop(idle);
    }

    #[test]
    fn a_crowd_delays_the_browser_and_nothing_more() {
        let crowd = |host: &str| (0..VISITORS).map(|_| TcpStream::connect(host).unwrap()).collect::<Vec<_>>();
        let (listener, host) = listen();
        let (idle, started) = (crowd(&host), Instant::now());
        assert_eq!(visit(&host, "/auth/callback?state=right&code=x").0, 200);
        assert!(started.elapsed() > LONGEST_VISIT / 2, "there is no limit to visitors");
        assert_eq!(listener.wait(soon(), &Cancel::default()), Ok(code("x", None)));
        drop(idle);

        let (listener, host) = listen();
        let (_idle, started) = (crowd(&host), Instant::now());
        drop(listener);
        assert!(started.elapsed() < Duration::from_secs(1), "closing had to wait for the crowd");
    }

    #[test]
    fn a_flood_is_cut_off() {
        let (listener, host) = listen();
        let mut stream = TcpStream::connect(&host).unwrap();
        let line = format!("X-Filler: {}\r\n", "x".repeat(1000));
        let mut sent = stream.write_all(b"GET /auth/callback?state=right&code=x HTTP/1.1\r\n");
        for _ in 0..100_000 {
            if sent.is_err() {
                break;
            }
            sent = stream.write_all(line.as_bytes());
        }
        assert!(sent.is_err(), "it reads without a limit");
        assert_eq!(visit(&host, "/auth/callback?state=right&code=x").0, 200);
        assert_eq!(listener.wait(soon(), &Cancel::default()), Ok(code("x", None)));
    }

    #[test]
    fn stop_and_the_deadline_close_the_listener() {
        let (listener, host) = listen();
        assert!(!is_free(&host));
        let cancel = Cancel::default();
        cancel.trip();
        assert_eq!(listener.wait(soon(), &cancel), Err(Trouble::Stopped));
        assert!(is_free(&host), "still listening after Stop");
        let (listener, host) = listen();
        assert_eq!(listener.wait(Instant::now(), &Cancel::default()), Err(Trouble::Late));
        assert!(is_free(&host), "still listening after the deadline");
        let (listener, host) = listen();
        let started = Instant::now();
        drop(listener);
        assert!(is_free(&host), "still listening after an error");
        assert!(started.elapsed() < Duration::from_secs(1), "closing was slow");
    }
}
