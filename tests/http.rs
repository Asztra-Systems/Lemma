//! The HTTP layer against a loopback server. No other machine is contacted.

mod support;

use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use lemma::cancel::Cancel;
use lemma::http::{Client, Request, Response, Trouble};
use serde_json::json;
use support::PATIENCE;
use support::server::{Gate, REQUEST_ID, Server};

fn post(url: &str) -> Request<'_> {
    Request { url, bearer: Some("synthetic-token"), headers: &[], body: Some(("application/json", b"{}".to_vec())) }
}

fn get(url: &str) -> Request<'_> {
    Request { url, bearer: None, headers: &[], body: None }
}

fn client() -> Client {
    Client::new(false)
}

fn send(client: &Client, request: Request<'_>) -> Result<Response, Trouble> {
    client.send(request, None, &Cancel::default())
}

#[test]
fn a_request_carries_what_it_was_given_and_nothing_else() {
    let server = Server::start(|_, reply| {
        reply.full(201, &[("x-request-id", REQUEST_ID), ("retry-after", "7")], "created");
    });
    let response = send(&client(), post(&format!("{}/v1/x", server.url()))).unwrap();
    assert_eq!((response.status, response.id.as_deref(), response.retry_after), (201, Some(REQUEST_ID), Some(7)));
    assert_eq!(response.bytes(100).unwrap(), b"created");
    let request = server.received().remove(0);
    assert_eq!((request.method.as_str(), request.path.as_str(), request.body.as_str()), ("POST", "/v1/x", "{}"));
    let mut names: Vec<_> = request.headers.keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(names, ["accept", "authorization", "content-length", "content-type", "host", "user-agent"]);
    assert_eq!(request.header("authorization"), "Bearer synthetic-token");
    assert_eq!(request.header("user-agent"), concat!("lemma/", env!("CARGO_PKG_VERSION")));

    // A name that something on the way has added does not hide the one that helps.
    let other = Server::start(|_, reply| reply.full(200, &[("x-request-id", "a b"), ("request-id", REQUEST_ID)], ""));
    assert_eq!(send(&client(), get(&other.url())).unwrap().id.as_deref(), Some(REQUEST_ID));

    send(&client(), get(&server.url())).unwrap();
    let request = server.received().remove(1);
    assert_eq!((request.method.as_str(), request.headers.get("authorization")), ("GET", None));
}

#[test]
fn a_body_is_read_up_to_its_limit() {
    let server = Server::start(|_, reply| reply.full(200, &[], &"x".repeat(1000)));
    assert_eq!(send(&client(), get(&server.url())).unwrap().bytes(1000).unwrap().len(), 1000);
    assert_eq!(send(&client(), get(&server.url())).unwrap().bytes(999).unwrap_err(), Trouble::TooLarge);
}

#[test]
fn a_redirect_is_never_followed() {
    let other = Server::start(|_, reply| reply.full(200, &[], "stolen"));
    let location = other.url();
    let server = Server::start(move |_, reply| reply.full(307, &[("location", &location)], ""));
    for request in [post(&server.url()), get(&server.url())] {
        assert_eq!(send(&client(), request).unwrap().status, 307);
    }
    assert_eq!(other.connections(), 0);
}

#[test]
fn a_production_client_speaks_https_only() {
    let server = Server::start(|_, reply| reply.full(200, &[], ""));
    let result = send(&Client::new(true), post(&server.url()));
    assert_eq!(result.err(), Some(Trouble::Unreachable));
    assert_eq!(server.connections(), 0);
}

#[test]
fn it_is_known_whether_a_failed_request_left_this_computer() {
    // Nobody listens here any more.
    let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let gone = format!("http://{gone}");
    let server = Server::start(|_, reply| reply.hang_up());
    for request in [post, get] {
        assert_eq!(send(&client(), request(&gone)).err(), Some(Trouble::Unreachable));
        assert_eq!(send(&client(), request(&server.url())).err(), Some(Trouble::Broken));
    }
    assert_eq!(server.received().len(), 2, "a request was repeated");

    let server = Server::start(|_, reply| {
        reply.stream();
        reply.chunk(b"data: 1\n\n");
        reply.hang_up();
    });
    assert_eq!(send(&client(), post(&server.url())).unwrap().bytes(100).unwrap_err(), Trouble::Broken);
    assert_eq!(server.received().len(), 1, "a request was repeated");
}

#[test]
fn stop_ends_a_request_that_gets_no_answer() {
    let (gate, (told, closed)) = (Gate::new(), channel());
    let held = gate.clone();
    let server = Server::start(move |request, reply| {
        if request.path == "/held" {
            held.hold();
            told.send(reply.closed_by_client()).unwrap();
        } else {
            reply.full(200, &[], "fine");
        }
    });
    let (client, cancel) = (Arc::new(client()), Cancel::default());
    let (sender, stopper, url) = (client.clone(), cancel.clone(), format!("{}/held", server.url()));
    let waiting = std::thread::spawn(move || sender.send(post(&url), None, &stopper).err());
    gate.reached(1);
    cancel.trip();
    // The server still has not answered at this point.
    assert_eq!(waiting.join().unwrap(), Some(Trouble::Stopped));
    gate.open();
    assert!(closed.recv_timeout(PATIENCE).unwrap(), "the connection stayed open");
    // The next request is not affected.
    assert_eq!(send(&client, get(&server.url())).unwrap().bytes(10).unwrap(), b"fine");
}

#[test]
fn stop_ends_a_response_that_never_finishes() {
    let (gate, (told, closed)) = (Gate::new(), channel());
    let held = gate.clone();
    let server = Server::start(move |_, reply| {
        reply.stream();
        reply.chunk(b"first");
        // Until the gate opens, this server does not notice that anybody has left.
        held.hold();
        told.send(reply.closed_by_client()).unwrap();
    });
    let cancel = Cancel::default();
    let mut response = client().send(post(&server.url()), None, &cancel).unwrap();
    assert_eq!(response.chunk().unwrap().unwrap(), b"first");
    let reading = std::thread::spawn(move || response.chunk());
    // Gives the read time to begin. On Windows, closing a socket does not wake somebody who already waits for it.
    std::thread::sleep(Duration::from_millis(50));
    cancel.trip();
    assert_eq!(reading.join().unwrap(), Err(Trouble::Stopped));
    gate.open();
    assert!(closed.recv_timeout(PATIENCE).unwrap(), "the connection stayed open");
    // A request that comes after Stop is not even sent.
    assert_eq!(client().send(post(&server.url()), None, &cancel).err(), Some(Trouble::Stopped));
    assert_eq!(server.received().len(), 1);
}

#[test]
fn a_deadline_covers_the_whole_exchange() {
    let server = Server::start(|request, reply| {
        if request.path == "/body" {
            reply.stream();
            reply.chunk(b"first");
        }
        reply.closed_by_client();
    });
    let start = Instant::now();
    let soon = || Some(Instant::now() + Duration::from_millis(500));
    let (client, cancel) = (client(), Cancel::default());
    assert_eq!(client.send(post(&server.url()), soon(), &cancel).err(), Some(Trouble::Late));
    let response = client.send(post(&format!("{}/body", server.url())), soon(), &cancel).unwrap();
    assert_eq!(response.bytes(100).unwrap_err(), Trouble::Late);
    assert!(start.elapsed() < PATIENCE / 6, "{:?}", start.elapsed());
    let passed = Some(Instant::now());
    let before = server.received().len();
    assert_eq!(client.send(post(&server.url()), passed, &cancel).err(), Some(Trouble::TooLate));
    assert_eq!(server.received().len(), before, "sent after the deadline");
}

#[test]
fn a_finished_response_leaves_its_connection_for_the_next_request() {
    let (gate, (told, ended)) = (Gate::new(), channel());
    let held = gate.clone();
    let server = Server::start(move |_, reply| {
        reply.stream();
        reply.event(&json!({"type": "last"}));
        held.hold();
        reply.end();
        told.send(()).unwrap();
    });
    let client = client();
    for _ in 0..3 {
        let mut response = send(&client, post(&server.url())).unwrap();
        assert!(response.chunk().unwrap().is_some());
        gate.open();
        ended.recv_timeout(PATIENCE).unwrap();
        // The end of the body has arrived, but nobody has read it.
        response.recycle();
    }
    assert_eq!((server.received().len(), server.connections()), (3, 1));
}

#[test]
fn recycling_does_not_wait_for_a_server_that_keeps_talking() {
    let (told, closed) = channel();
    let server = Server::start(move |_, reply| {
        reply.stream();
        reply.chunk(b"last event");
        told.send(reply.closed_by_client()).unwrap();
    });
    let client = client();
    for _ in 0..2 {
        let mut response = send(&client, post(&server.url())).unwrap();
        response.chunk().unwrap();
        // This returns although the server never ends the response, and the client stays usable.
        response.recycle();
        assert!(closed.recv_timeout(PATIENCE).unwrap(), "the connection stayed open");
    }
    assert_eq!((server.received().len(), server.connections()), (2, 2));
}

#[test]
fn stopping_one_request_leaves_the_others_alone() {
    let gate = Gate::new();
    let held = gate.clone();
    let server = Server::start(move |_, reply| {
        reply.stream();
        reply.chunk(b"first");
        held.hold();
        reply.chunk(b"second");
        reply.end();
    });
    let (client, stopped, other) = (client(), Cancel::default(), Cancel::default());
    let first = client.send(post(&server.url()), None, &stopped).unwrap();
    let second = client.send(post(&server.url()), None, &other).unwrap();
    gate.reached(2);
    stopped.trip();
    assert_eq!(first.bytes(100).unwrap_err(), Trouble::Stopped);
    gate.open();
    gate.open();
    assert_eq!(second.bytes(100).unwrap(), b"firstsecond");
}
