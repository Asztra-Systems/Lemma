//! There is no isolation for programs on this system yet, so nothing runs.
#![allow(dead_code)]

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{Halt, Requirement, Step, Trouble};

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
    pub is_own: bool,
}

impl Ran {
    pub fn is_short(&self) -> bool {
        false
    }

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

pub fn run(_: &Install, place: &mut Place, _: u32, _: &str, _: &[PathBuf], _: Limits, _: Desk) -> io::Result<Ran> {
    match *place {}
}

/// Nothing could use a package.
pub const DOWNLOAD: u64 = 0;

pub struct Wheel {
    pub name: String,
    pub version: String,
}

pub struct Ready {
    pub wheels: Vec<Wheel>,
    pub folders: Vec<PathBuf>,
    pub got: (usize, u64),
}

pub struct Kept {
    pub name: String,
    pub version: String,
    pub bytes: u64,
}

pub struct Shelf(Arc<Install>);

impl Shelf {
    pub fn new(install: Arc<Install>, _: &Path) -> Self {
        Self(install)
    }

    pub fn has(&self, _: &[Requirement]) -> bool {
        match *self.0 {}
    }

    pub fn unfamiliar(&self, _: &[Requirement]) -> Vec<String> {
        match *self.0 {}
    }

    pub fn prepare(&self, _: &[Requirement], _: &Halt, _: &dyn Fn(Step)) -> Result<Ready, Trouble> {
        match *self.0 {}
    }

    pub fn kept(&self) -> Vec<Kept> {
        match *self.0 {}
    }

    pub fn folder(&self) -> &Path {
        match *self.0 {}
    }

    pub fn remove(&self, _: Option<&[Requirement]>) -> io::Result<Option<bool>> {
        match *self.0 {}
    }
}
