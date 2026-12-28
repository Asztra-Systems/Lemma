//! A proxy that wants to know more than where a request goes. It answers in the name of every server, with a
//! certificate that nobody but itself vouches for.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread::JoinHandle;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use rustls::crypto::aws_lc_rs::default_provider;
use rustls::pki_types::PrivatePkcs8KeyDer;
use rustls::{ServerConfig, ServerConnection};

use super::PATIENCE;

pub struct Trap {
    address: SocketAddr,
    visits: JoinHandle<Vec<Visit>>,
}

/// One connection that was meant for somebody else.
#[derive(Debug)]
pub struct Visit {
    /// What every proxy is told.
    pub head: String,
    /// Whether the client got as far as seeing the certificate.
    pub was_shown: bool,
    /// What the client said in confidence.
    pub heard: Vec<u8>,
}

const LAST: &str = "LAST\r\n\r\n";

impl Trap {
    pub fn set() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        // One after another, so the last visitor knows that all others are accounted for.
        let receive = move || listener.incoming().map_while(|stream| visit(stream.unwrap())).collect();
        Self { address, visits: std::thread::spawn(receive) }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// Everybody who came. No child may be left that could still come.
    pub fn visits(self) -> Vec<Visit> {
        TcpStream::connect(self.address).unwrap().write_all(LAST.as_bytes()).unwrap();
        self.visits.join().unwrap()
    }
}

fn visit(mut stream: TcpStream) -> Option<Visit> {
    stream.set_read_timeout(Some(PATIENCE)).unwrap();
    let (mut head, mut byte) = (Vec::new(), [0]);
    while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|count| count == 1) {
        head.extend(byte);
    }
    let head = String::from_utf8(head).unwrap();
    if head == LAST {
        return None;
    }
    let host = head.strip_prefix("CONNECT ").and_then(|rest| rest.split_once(':')).map(|(host, _)| host.to_owned());
    let (was_shown, heard) = host.map_or_else(Default::default, |host| pretend(stream, &host));
    Some(Visit { head, was_shown, heard })
}

fn pretend(mut stream: TcpStream, host: &str) -> (bool, Vec<u8>) {
    stream.write_all(b"HTTP/1.1 200 Connected\r\n\r\n").unwrap();
    let (_, config) = identity(host);
    let mut session = ServerConnection::new(Arc::new(config)).unwrap();
    let mut heard = Vec::new();
    let _ = rustls::Stream::new(&mut session, &mut stream).read_to_end(&mut heard);
    (session.negotiated_cipher_suite().is_some(), heard)
}

/// Everything that a server needs to be this host for whoever trusts its certificate.
pub fn identity(host: &str) -> (Vec<u8>, ServerConfig) {
    let key = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &SystemRandom::new()).unwrap();
    let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, key.as_ref()).unwrap();
    let certificate = certificate(host, &pair);
    let config = ServerConfig::builder_with_provider(Arc::new(default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate.clone().into()], PrivatePkcs8KeyDer::from(key.as_ref().to_vec()).into())
        .unwrap();
    (certificate, config)
}

/// A valid certificate for this host, except that no authority has signed it.
fn certificate(host: &str, key: &EcdsaKeyPair) -> Vec<u8> {
    let ecdsa_with_sha256 = der(0x30, &[b"\x06\x08\x2a\x86\x48\xce\x3d\x04\x03\x02"]);
    let common_name = der(0x30, &[b"\x06\x03\x55\x04\x03", &der(0x0c, &[host.as_bytes()])]);
    let name = der(0x30, &[&der(0x31, &[&common_name])]);
    let validity = der(0x30, &[&der(0x17, &[b"200101000000Z"]), &der(0x17, &[b"491231235959Z"])]);
    let p256 = der(0x30, &[b"\x06\x07\x2a\x86\x48\xce\x3d\x02\x01\x06\x08\x2a\x86\x48\xce\x3d\x03\x01\x07"]);
    let public_key = der(0x30, &[&p256, &der(0x03, &[b"\0", key.public_key().as_ref()])]);
    let hosts = der(0x30, &[&der(0x82, &[host.as_bytes()])]);
    let subject_alternative_name = der(0x30, &[b"\x06\x03\x55\x1d\x11", &der(0x04, &[&hosts])]);
    let extensions = der(0xa3, &[&der(0x30, &[&subject_alternative_name])]);
    let version_and_serial = b"\xa0\x03\x02\x01\x02\x02\x01\x01";
    let parts = [version_and_serial, &*ecdsa_with_sha256, &name, &validity, &name, &public_key, &extensions];
    let content = der(0x30, &parts);
    let signature = key.sign(&SystemRandom::new(), &content).unwrap();
    der(0x30, &[&content, &ecdsa_with_sha256, &der(0x03, &[b"\0", signature.as_ref()])])
}

fn der(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let content = parts.concat();
    let length = u16::try_from(content.len()).unwrap().to_be_bytes();
    let head = match content.len() {
        0..128 => vec![tag, length[1]],
        128..256 => vec![tag, 0x81, length[1]],
        _ => vec![tag, 0x82, length[0], length[1]],
    };
    [head, content].concat()
}
