//! A package index on this computer. It has the pages and the files of a real one, and the files are made here.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use lemma_exec::place::sum;

use super::server::{Gate, Received, Reply, Server};

/// What the index does wrong with one file.
#[derive(Clone)]
pub enum Fault {
    /// So many times, half of it comes and then nothing more.
    Cut(u32),
    /// Something else comes than what the page has announced.
    Other,
    /// It waits here once half of it has come.
    Hold(Arc<Gate>),
}

#[derive(Clone)]
struct Held {
    bytes: Arc<Vec<u8>>,
    metadata: Option<String>,
    fault: Option<Fault>,
}

type Files = Arc<Mutex<BTreeMap<String, Held>>>;

/// What it answers instead of its own page, with a status. If that is about another place, the text is its address.
type Pages = Arc<Mutex<BTreeMap<String, (u16, String)>>>;

/// Whether nobody gets an answer any more.
type Silent = Arc<AtomicBool>;

pub struct Index {
    server: Server,
    files: Files,
    pages: Pages,
    silent: Silent,
}

impl Index {
    pub fn start() -> Self {
        let (files, pages, silent) = (Files::default(), Pages::default(), Silent::default());
        let (held, odd, is_silent) = (files.clone(), pages.clone(), silent.clone());
        let server = Server::start(move |request, reply| match is_silent.load(Ordering::SeqCst) {
            true => reply.hang_up(),
            false => match odd.lock().unwrap().get(&request.path) {
                Some((200, page)) => reply.full(200, &[("content-type", "text/html")], page),
                Some((status, place)) => reply.full(*status, &[("location", place)], ""),
                None => answer(&held, request, reply),
            },
        });
        Self { server, files, pages, silent }
    }

    pub fn url(&self) -> String {
        self.server.url()
    }

    /// Adds a wheel with these files. A name that begins with a dot is one of its metadata.
    pub fn add(&self, name: &str, version: &str, needs: &[&str], files: &[(&str, &str)]) -> &Self {
        let mut metadata = format!("Metadata-Version: 2.1\nName: {name}\nVersion: {version}\n");
        needs.iter().for_each(|needed| metadata += &format!("Requires-Dist: {needed}\n"));
        // In the name of a file a hyphen is what separates its parts.
        let own = name.replace('-', "_");
        let about = format!("{own}-{version}.dist-info");
        let wheel = "Wheel-Version: 1.0\nGenerator: test\nRoot-Is-Purelib: true\nTag: py3-none-any\n";
        let mut all = vec![(format!("{about}/METADATA"), metadata.clone()), (format!("{about}/WHEEL"), wheel.into())];
        all.extend(files.iter().map(|(name, text)| match name.strip_prefix('.') {
            Some(name) if !name.starts_with('.') => (format!("{about}/{name}"), (*text).to_owned()),
            _ => ((*name).to_owned(), (*text).to_owned()),
        }));
        let held = Held { bytes: zip(&all).into(), metadata: Some(metadata), fault: None };
        self.files.lock().unwrap().insert(format!("{own}-{version}-py3-none-any.whl"), held);
        self
    }

    /// Adds any other file.
    pub fn put(&self, file: &str, bytes: Vec<u8>) {
        self.files.lock().unwrap().insert(file.into(), Held { bytes: bytes.into(), metadata: None, fault: None });
    }

    /// From now on this path has this page, or the address of another one.
    pub fn page(&self, path: &str, status: u16, page: &str) {
        self.pages.lock().unwrap().insert(path.into(), (status, page.into()));
    }

    /// Somebody has taken this file away again.
    pub fn withdraw(&self, file: &str) {
        self.files.lock().unwrap().remove(file).unwrap();
    }

    pub fn fail(&self, file: &str, fault: Option<Fault>) {
        self.files.lock().unwrap().get_mut(file).unwrap().fault = fault;
    }

    /// From now on it is as if there were no network.
    pub fn vanish(&self) {
        self.silent.store(true, Ordering::SeqCst);
    }

    /// How often somebody has asked for a whole file of this package, for whatever version.
    pub fn downloads(&self, name: &str) -> usize {
        let is_it = |request: &Received| {
            request.method == "GET"
                && request.path.starts_with(&format!("/files/{}-", name.replace('-', "_")))
                && !request.path.ends_with(".metadata")
        };
        self.server.received().iter().filter(|request| is_it(request)).count()
    }

    pub fn requests(&self) -> Vec<Received> {
        self.server.received()
    }
}

fn answer(files: &Files, request: &Received, reply: &mut Reply) {
    let held = files.lock().unwrap().clone();
    let hash = |bytes: &[u8]| sum(&mut &*bytes).unwrap().map(|byte| format!("{byte:02x}")).concat();
    if let Some(name) = request.path.strip_prefix("/simple/").and_then(|name| name.strip_suffix('/')) {
        let is_it = |file: &str| file.split('-').next().unwrap().replace('_', "-") == name;
        let links: String = held
            .iter()
            .filter(|(file, _)| is_it(file))
            .map(|(file, held)| {
                let about = held.metadata.as_ref().map(|text| hash(text.as_bytes()));
                let about = about.map(|hash| format!(" data-core-metadata=\"sha256={hash}\"")).unwrap_or_default();
                format!("<a href=\"/files/{file}#sha256={}\"{about}>{file}</a>\n", hash(&held.bytes))
            })
            .collect();
        let status = if links.is_empty() { 404 } else { 200 };
        let page = format!("<!DOCTYPE html><html><body>{links}</body></html>");
        return reply.full(status, &[("content-type", "text/html")], &page);
    }
    let name = request.path.strip_prefix("/files/").unwrap_or_default();
    if let Some(metadata) = name.strip_suffix(".metadata").and_then(|name| held.get(name)?.metadata.clone()) {
        return reply.full(200, &[], &metadata);
    }
    let Some(Held { bytes, fault, .. }) = held.get(name) else { return reply.full(404, &[], "") };
    if request.method == "HEAD" {
        return reply.file(bytes.len(), &[]);
    }
    let half = &bytes[..bytes.len() / 2];
    match fault {
        Some(Fault::Cut(1..)) => {
            if let Some(Fault::Cut(left)) = &mut files.lock().unwrap().get_mut(name).unwrap().fault {
                *left -= 1;
            }
            reply.file(bytes.len(), half);
            reply.hang_up();
        }
        Some(Fault::Other) => reply.file(bytes.len(), &vec![b'x'; bytes.len()]),
        Some(Fault::Hold(gate)) => {
            reply.file(bytes.len(), half);
            gate.hold();
            reply.more(&bytes[half.len()..]);
        }
        _ => reply.file(bytes.len(), bytes),
    }
}

/// An archive of these files as they are, without compression.
pub fn zip(files: &[(String, String)]) -> Vec<u8> {
    let (mut all, mut list) = (Vec::new(), Vec::new());
    for (name, text) in files {
        let mut check = !0_u32;
        for byte in text.bytes() {
            check ^= u32::from(byte);
            for _ in 0..8 {
                check = (check >> 1) ^ (0xedb8_8320 & (check & 1).wrapping_neg());
            }
        }
        let (size, at) = ((text.len() as u32).to_le_bytes(), (all.len() as u32).to_le_bytes());
        // Version, flags, method, time and date, then the sum, both sizes and both lengths.
        let mut about = vec![20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0x5a];
        about.extend((!check).to_le_bytes().into_iter().chain(size).chain(size));
        about.extend((name.len() as u16).to_le_bytes().into_iter().chain([0, 0]));
        all.extend(b"PK\x03\x04".iter().chain(&about).chain(name.as_bytes()).chain(text.as_bytes()));
        list.extend(b"PK\x01\x02\x14\x00".iter().chain(&about));
        list.extend([0; 10].into_iter().chain(at).chain(name.bytes()));
    }
    let count = (files.len() as u16).to_le_bytes();
    let (size, at) = ((list.len() as u32).to_le_bytes(), (all.len() as u32).to_le_bytes());
    all.extend(list);
    all.extend(b"PK\x05\x06\0\0\0\0".iter().chain(&count).chain(&count).chain(&size).chain(&at).chain(&[0, 0]));
    all
}
