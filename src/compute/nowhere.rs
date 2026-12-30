//! There is no isolation for programs on this system yet, so nothing runs.

use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

pub enum Install {}

impl Install {
    pub fn own() -> Option<Self> {
        None
    }

    pub fn missing(&self) -> Option<&'static str> {
        match *self {}
    }
}

#[derive(Clone)]
pub struct Stop;

impl Stop {
    pub fn stop(&self) {}

    pub fn stop_at(&self, _: Instant) {}
}

pub struct Desk;

impl Desk {
    pub fn new() -> Self {
        Self
    }

    pub fn stop(&self) -> Stop {
        Stop
    }
}

pub struct Limits {
    pub wall_ms: u64,
    pub cpu_ms: u64,
    pub memory: u64,
    pub processes: u32,
    pub output: u64,
    pub disk: u64,
    pub files: u64,
}

#[derive(Clone, Copy)]
pub enum Status {
    Exited,
    Cancelled,
    WallLimit,
    CpuLimit,
    OutputLimit,
    DiskLimit,
    Refused,
    Lost,
}

pub struct Ran {
    pub status: Status,
    pub code: Option<i32>,
    pub why: Option<&'static str>,
    pub exception: Option<Raised>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub peak_memory: u64,
    pub time: Duration,
    pub is_full: bool,
}

pub struct Raised {
    pub name: String,
    pub is_memory: bool,
}

impl Ran {
    pub fn trouble(&self) -> Option<&'static str> {
        self.why
    }
}

pub enum Place {}

impl Place {
    pub fn new(_: &Path, _: &str) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn is_for(&self, _: &str) -> bool {
        match *self {}
    }

    pub fn is_new(&self) -> bool {
        match *self {}
    }
}

pub fn sweep_all(_: &Path) {}

pub fn run(_: &Install, place: &mut Place, _: u32, _: &str, _: Limits, _: Desk) -> io::Result<Ran> {
    match *place {}
}
