//! Files from public servers.
//!
//! Whoever wants one says where it is, how large it may be and what its SHA-256 is. Nothing is unpacked or read here, and what is
//! not exactly that file is never handed on. Somebody who does not know the SHA-256 before has another way to tell whether it is
//! the right one, or says so to whoever has to decide about it.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use lemma_exec::place::{free, sum};

use super::sandbox::hex;
use super::{Halt, Trouble};
use crate::http::{self, Client, Request};

const TRIES: usize = 3;
/// How long to wait before the next try. If the server asks for more it gets that, up to the longest one.
const PAUSES: [Duration; TRIES - 1] = [Duration::from_secs(1), Duration::from_secs(4)];
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// So often may a server send somebody on.
const TURNS: usize = 3;

pub struct Want<'a> {
    pub url: &'a str,
    /// What the address begins with if this server sends somebody on, such as to where it keeps its files. Nobody goes anywhere
    /// else.
    pub onward: &'a [&'a str],
    /// Not more than so many bytes.
    pub most: u64,
    pub sha256: Option<&'a str>,
    /// So much of the disk has to stay free, and so many times its size is needed until all is done.
    pub free: u64,
    pub times: u64,
}

/// Why it is not here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Miss {
    Stopped,
    /// Nobody allows that it is fetched.
    Denied,
    Slow,
    Offline,
    /// The server does not have it any more.
    Gone,
    Large,
    /// It is something else.
    Damaged,
    DiskLow,
    Storage,
}

impl Miss {
    fn of(why: http::Trouble, halt: &Halt) -> Self {
        match why {
            _ if halt.is_over() => Self::Stopped,
            http::Trouble::Silent => Self::Slow,
            _ => Self::Offline,
        }
    }
}

/// Puts it there and returns its size. What passes gets another try, and whoever gets further each time gets there. If the SHA-256
/// is known, what is there from an earlier try counts. `tell` hears how much has come, and of how much.
pub fn fetch(
    client: &Client,
    want: &Want<'_>,
    to: &Path,
    halt: &Halt,
    tell: &dyn Fn(u64, Option<u64>),
) -> Result<u64, Miss> {
    let (mut tries, mut most) = (0, 0);
    loop {
        let Failed(miss, asked) = match once(client, want, to, halt, tell) {
            Ok(bytes) => return Ok(bytes),
            Err(failed) => failed,
        };
        let has_come = fs::metadata(to).map_or(0, |about| about.len());
        if has_come > most {
            (tries, most) = (0, has_come);
        }
        let own = PAUSES.get(tries).copied().unwrap_or_default();
        let pause = asked.map_or(own, |seconds| own.max(Duration::from_secs(seconds)));
        tries += 1;
        let can_pass = matches!(miss, Miss::Offline | Miss::Slow | Miss::Damaged);
        if !can_pass || tries >= TRIES || pause > LONGEST_PAUSE {
            return Err(miss);
        }
        let end = Instant::now() + pause;
        while Instant::now() < end {
            halt.check().map_err(|_| Miss::Stopped)?;
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Why a try has brought nothing, and how many seconds the server wants somebody to wait.
struct Failed(Miss, Option<u64>);

impl From<Miss> for Failed {
    fn from(miss: Miss) -> Self {
        Self(miss, None)
    }
}

fn once(
    client: &Client,
    want: &Want<'_>,
    to: &Path,
    halt: &Halt,
    tell: &dyn Fn(u64, Option<u64>),
) -> Result<u64, Failed> {
    halt.check().map_err(|_| Miss::Stopped)?;
    let is_it = |sha256: &str| File::open(to).and_then(|mut file| sum(&mut file)).is_ok_and(|sum| hex(&sum) == sha256);
    let mut done = want.sha256.and_then(|_| fs::metadata(to).ok()).map_or(0, |about| about.len());
    if done > 0 && want.sha256.is_some_and(is_it) {
        tell(done, Some(done));
        return Ok(done);
    }
    if done >= want.most {
        done = 0;
    }
    if !halt.may_fetch() {
        return Err(Miss::Denied.into());
    }
    let range = format!("bytes={done}-");
    let headers = [("range", &*range)];
    let headers = if done > 0 { &headers[..] } else { &[] };
    let latest = halt.sooner(None);
    let (mut url, mut turns) = (want.url.to_owned(), 0);
    let mut response = loop {
        let request = Request { url: &url, bearer: None, headers, body: None };
        let response = client.send(request, latest, &halt.cancel).map_err(|why| Miss::of(why, halt))?;
        match (response.status, &response.location) {
            (206, _) if done > 0 => break response,
            (200, _) => {
                done = 0;
                break response;
            }
            (404 | 410, _) => return Err(Miss::Gone.into()),
            // What is there is more than there should be.
            (416, _) if done > 0 => {
                let _ = fs::remove_file(to);
                return Err(Miss::Damaged.into());
            }
            (301 | 302 | 303 | 307 | 308, Some(next))
                if turns < TURNS && want.onward.iter().any(|start| next.starts_with(start)) =>
            {
                (url, turns) = (next.clone(), turns + 1);
            }
            _ => return Err(Failed(Miss::Offline, response.retry_after)),
        }
    };
    let all = response.length.map(|length| length.saturating_add(done));
    let large = || {
        let _ = fs::remove_file(to);
        Miss::Large
    };
    if all.unwrap_or(0) > want.most {
        return Err(large().into());
    }
    let room = to.parent().and_then(free).unwrap_or(0);
    let more = all.unwrap_or(want.most) - done;
    if room < want.free.saturating_add(more.saturating_mul(want.times)) {
        return Err(Miss::DiskLow.into());
    }
    let mut options = OpenOptions::new();
    let file = if done > 0 { options.append(true) } else { options.write(true).create(true).truncate(true) };
    let mut file = file.open(to).map_err(|_| Miss::Storage)?;
    tell(done, all);
    while let Some(chunk) = response.chunk().map_err(|why| Miss::of(why, halt))? {
        halt.check().map_err(|_| Miss::Stopped)?;
        let earlier = done >> 20;
        done += chunk.len() as u64;
        if done > want.most {
            return Err(large().into());
        }
        file.write_all(&chunk).map_err(|_| Miss::Storage)?;
        if done >> 20 != earlier {
            tell(done, all);
        }
    }
    drop(file);
    // What is on the disk counts, not what has come.
    if want.sha256.is_none_or(is_it) {
        return Ok(done);
    }
    let _ = fs::remove_file(to);
    Err(Miss::Damaged.into())
}

/// How large a file is, if its server says so. Nothing of it comes here.
pub fn length(client: &Client, url: &str, halt: &Halt) -> Result<Option<u64>, Miss> {
    if !halt.may_fetch() {
        return Err(Miss::Denied);
    }
    let latest = halt.sooner(Some(Instant::now() + Duration::from_secs(30)));
    let response = client.head(url, latest, &halt.cancel).map_err(|why| Miss::of(why, halt))?;
    match response.status {
        200 => Ok(response.length),
        404 | 410 => Err(Miss::Gone),
        // Not every server answers this. Whoever gets the file sees how large it is.
        _ => Ok(None),
    }
}

/// The reason in the words of whoever wanted it: which codes these are.
pub fn trouble(miss: Miss, [offline, slow, gone, large, damaged]: [&'static str; 5]) -> Trouble {
    Trouble::new(match miss {
        Miss::Stopped => "stopped",
        Miss::Denied => "acquire_denied",
        Miss::Slow => slow,
        Miss::Offline => offline,
        Miss::Gone => gone,
        Miss::Large => large,
        Miss::Damaged => damaged,
        Miss::DiskLow => "disk_low",
        Miss::Storage => "storage",
    })
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    use super::*;

    /// What the server says to one request: the status, more lines of the head, the size that it names, and what comes of it.
    type Answer = (u16, &'static str, usize, &'static str);

    /// What has come of it, how long that took, and which part each request wanted.
    type Seen = (Result<u64, Miss>, Duration, Vec<String>);

    /// Gets a file from a server that says exactly this. `there` is what an earlier try has left.
    fn get(name: &str, there: &str, answers: &[Answer], halt: &Halt) -> Seen {
        let folder = std::env::temp_dir().join(format!("lemma-fetch-{}-{name}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let to = folder.join("file");
        fs::write(&to, there).unwrap();
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", server.local_addr().unwrap());
        let sha256 = hex(&sum(&mut "0123456789".as_bytes()).unwrap());
        let want = Want { url: &url, onward: &[], most: 100, sha256: Some(&sha256), free: 0, times: 1 };
        let done = std::thread::scope(|scope| {
            let seen = scope.spawn(|| {
                let mut seen = Vec::new();
                for (status, more, size, content) in answers {
                    let (mut stream, _) = server.accept().unwrap();
                    let mut lines = BufReader::new(stream.try_clone().unwrap()).lines().map(Result::unwrap);
                    let head: Vec<_> = lines.by_ref().take_while(|line| !line.is_empty()).collect();
                    let range = head.iter().find_map(|line| line.strip_prefix("range: "));
                    seen.push(range.unwrap_or("all").to_owned());
                    let head = format!("HTTP/1.1 {status} Scripted\r\n{more}content-length: {size}\r\n\r\n");
                    stream.write_all((head + content).as_bytes()).unwrap();
                }
                seen
            });
            let start = Instant::now();
            let done = fetch(&Client::direct(false), &want, &to, halt, &|_, _| {});
            let time = start.elapsed();
            assert!(done.is_err() || fs::read_to_string(&to).unwrap() == "0123456789", "{name}");
            (done, time, seen.join().unwrap())
        });
        fs::remove_dir_all(&folder).unwrap();
        done
    }

    #[test]
    fn a_download_goes_on_where_it_was_and_waits_before_it_tries_again() {
        const HALF: Answer = (200, "", 10, "01234");
        const BUSY: Answer = (503, "", 0, "");
        let at_once = |time: Duration| time < Duration::from_millis(900);
        let seconds = |time: Duration| time.as_secs();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let (done, time, ranges) = get("half", "", &[HALF, (206, "", 5, "56789")], &Halt::default());
                assert_eq!((done, seconds(time), &*ranges), (Ok(10), 1, &["all".into(), "bytes=5-".into()][..]));
            });
            scope.spawn(|| {
                // Whoever gets a bit further each time may try as often as it takes.
                let steps = [
                    (200, "", 10, "0"),
                    (206, "", 9, "1"),
                    (206, "", 8, "2"),
                    (206, "", 7, "3"),
                    (206, "", 6, "456789"),
                ];
                let (done, _, ranges) = get("steps", "", &steps, &Halt::default());
                assert_eq!((done, &*ranges[4]), (Ok(10), "bytes=4-"));
            });
            scope.spawn(|| {
                // An earlier Lemma was ended while this came, and this server only gives all of it.
                let (done, time, ranges) = get("whole", "0123", &[(200, "", 10, "0123456789")], &Halt::default());
                assert!(done == Ok(10) && at_once(time) && ranges == ["bytes=4-"], "{ranges:?}");
                let (done, _, ranges) = get("there", "0123456789", &[], &Halt::default());
                assert!(done == Ok(10) && ranges.is_empty());
            });
            scope.spawn(|| {
                // What is there belongs to something else, so everything comes again.
                let answers = [(206, "", 5, "56789"), (200, "", 10, "0123456789")];
                let (done, _, ranges) = get("other", "54321", &answers, &Halt::default());
                assert_eq!((done, &*ranges), (Ok(10), &["bytes=5-".into(), "all".into()][..]));
                let answers = [(416, "", 0, ""), (200, "", 10, "0123456789")];
                let (done, _, ranges) = get("long", "012345678901", &answers, &Halt::default());
                assert_eq!((done, &*ranges[1]), (Ok(10), "all"));
            });
            scope.spawn(|| {
                let (done, time, ranges) = get("busy", "", &[BUSY; 3], &Halt::default());
                assert_eq!((done, seconds(time), ranges.len()), (Err(Miss::Offline), 5, 3));
            });
            scope.spawn(|| {
                let later = [(429, "retry-after: 2\r\n", 0, ""), (200, "", 10, "0123456789")];
                let (done, time, _) = get("later", "", &later, &Halt::default());
                assert_eq!((done, seconds(time)), (Ok(10), 2));
                // Nobody waits for an hour here.
                let (done, time, _) = get("much", "", &[(503, "retry-after: 3600\r\n", 0, "")], &Halt::default());
                assert!(done == Err(Miss::Offline) && at_once(time));
            });
            scope.spawn(|| {
                let halt = Halt::default();
                let cancel = halt.cancel.clone();
                scope.spawn(move || {
                    std::thread::sleep(Duration::from_millis(500));
                    cancel.trip();
                });
                let (done, time, _) = get("stopped", "", &[BUSY], &halt);
                assert!(done == Err(Miss::Stopped) && at_once(time), "{time:?}");
            });
        });
    }
}
