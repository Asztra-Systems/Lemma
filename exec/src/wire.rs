//! What the two programs say to each other over the helper's standard streams. The program in the sandbox has streams of its
//! own, and what it writes only ever travels inside a frame that says so.

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};

use crate::key::Key;
use crate::{Event, PROTOCOL, Plan};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Output = 0,
    Error = 1,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    Event(Event),
    Text(Stream, Vec<u8>),
}

/// More than any valid plan, event or piece of output needs.
const MOST: usize = 256 << 10;

const HELLO: u8 = 1;
const PLAN: u8 = 2;
const EVENT: u8 = 3;
const OUTPUT: u8 = 4;
const ERROR: u8 = 5;
const SEEN: u8 = 6;

#[derive(Serialize, Deserialize, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
struct Hello {
    protocol: u32,
    version: String,
}

/// The version belongs to this crate, so two halves of different releases never work together. That both are also what was
/// built, Lemma knows from the content of the helper before it starts it.
fn hello() -> Hello {
    Hello { protocol: PROTOCOL, version: env!("CARGO_PKG_VERSION").to_owned() }
}

fn put(to: &mut impl Write, kind: u8, body: &[u8]) -> io::Result<()> {
    if body.len() > MOST {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut frame = Vec::with_capacity(body.len() + 5);
    frame.push(kind);
    frame.extend((body.len() as u32).to_le_bytes());
    frame.extend(body);
    to.write_all(&frame)?;
    to.flush()
}

/// Nothing at the end of the stream. A frame that breaks off or is too long is an error.
fn take(from: &mut impl Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0; 5];
    let mut length = 0;
    while length < head.len() {
        match from.read(&mut head[length..]) {
            Ok(0) if length == 0 => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(more) => length += more,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    let size = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if size > MOST {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut body = vec![0; size];
    from.read_exact(&mut body)?;
    Ok(Some((head[0], body)))
}

fn read<T: for<'a> Deserialize<'a>>(body: &[u8]) -> io::Result<T> {
    serde_json::from_slice(body).map_err(|_| io::ErrorKind::InvalidData.into())
}

#[cfg(any(feature = "mxc", test))]
pub fn greet(to: &mut impl Write) -> io::Result<()> {
    put(to, HELLO, &serde_json::to_vec(&hello())?)
}

/// Whether the other side is the one that belongs to this program.
pub fn is_greeted(from: &mut impl Read) -> io::Result<bool> {
    match take(from)? {
        Some((HELLO, body)) => Ok(read::<Hello>(&body).is_ok_and(|them| them == hello())),
        _ => Ok(false),
    }
}

/// What the helper gets: the plan, and the keys to its places.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Asked {
    pub plan: Plan,
    pub keys: Vec<Key>,
}

pub fn ask(to: &mut impl Write, asked: &Asked) -> io::Result<()> {
    put(to, PLAN, &serde_json::to_vec(asked)?)
}

#[cfg(any(feature = "mxc", test))]
pub fn asked(from: &mut impl Read) -> io::Result<Asked> {
    match take(from)? {
        Some((PLAN, body)) => read(&body),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

#[cfg(any(feature = "mxc", test))]
pub fn tell(to: &mut impl Write, event: &Event) -> io::Result<()> {
    put(to, EVENT, &serde_json::to_vec(event)?)
}

#[cfg(any(feature = "mxc", test))]
pub fn pass(to: &mut impl Write, stream: Stream, bytes: &[u8]) -> io::Result<()> {
    put(to, if stream == Stream::Output { OUTPUT } else { ERROR }, bytes)
}

/// Lemma has looked at the program that was named to it.
pub fn seen(to: &mut impl Write) -> io::Result<()> {
    put(to, SEEN, &[])
}

/// Whether there is such a word, and not the end.
#[cfg(feature = "mxc")]
pub fn is_seen(from: &mut impl Read) -> bool {
    matches!(take(from), Ok(Some((SEEN, body))) if body.is_empty())
}

/// The next thing that the helper has said, or nothing at the end.
pub fn told(from: &mut impl Read) -> io::Result<Option<Said>> {
    Ok(match take(from)? {
        None => None,
        Some((EVENT, body)) => Some(Said::Event(read(&body)?)),
        Some((OUTPUT, body)) => Some(Said::Text(Stream::Output, body)),
        Some((ERROR, body)) => Some(Said::Text(Stream::Error, body)),
        Some(_) => return Err(io::ErrorKind::InvalidData.into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_never_becomes_an_event() {
        let mut wire = Vec::new();
        let mut trick = Vec::new();
        tell(&mut trick, &Event::Exited { code: 0 }).unwrap();
        pass(&mut wire, Stream::Output, &trick).unwrap();
        tell(&mut wire, &Event::Exited { code: 3 }).unwrap();
        let mut from = &wire[..];
        assert!(matches!(told(&mut from), Ok(Some(Said::Text(Stream::Output, text))) if text == trick));
        assert!(matches!(told(&mut from), Ok(Some(Said::Event(Event::Exited { code: 3 })))));
        assert!(matches!(told(&mut from), Ok(None)));
    }

    #[test]
    fn broken_frames_are_errors_and_other_builds_are_strangers() {
        let mut wire = Vec::new();
        tell(&mut wire, &Event::Closed).unwrap();
        for length in 1..wire.len() {
            assert!(told(&mut &wire[..length]).is_err(), "{length}");
        }
        for wrong in [&b"\x03\xff\xff\xff\xff"[..], b"\x09\x00\x00\x00\x00", b"\x03\x02\x00\x00\x00{}", b"hello world"]
        {
            assert!(told(&mut &wrong[..]).is_err());
        }
        let mut wire = Vec::new();
        greet(&mut wire).unwrap();
        assert!(is_greeted(&mut &wire[..]).unwrap());
        assert!(asked(&mut &wire[..]).is_err());
        for (protocol, version) in [(PROTOCOL + 1, env!("CARGO_PKG_VERSION")), (PROTOCOL, "0.0.0")] {
            let mut wire = Vec::new();
            let other = Hello { protocol, version: version.into() };
            put(&mut wire, HELLO, &serde_json::to_vec(&other).unwrap()).unwrap();
            assert!(!is_greeted(&mut &wire[..]).unwrap());
        }
        assert!(!is_greeted(&mut &b"\x03\x02\x00\x00\x00{}"[..]).unwrap());
    }
}
