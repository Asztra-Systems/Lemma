//! There is no isolation for programs on this system yet, so nothing runs, and nothing in here can ever be made.

use std::time::Instant;

use super::{Accepted, KeptFile, Shown, Step, Waiting};
use crate::engine::{Ask, Control, Done, Permit, Tool, Tools};
use crate::workspace::Permission;

pub enum Install {}

impl Install {
    pub fn own() -> Option<Self> {
        None
    }
}

pub enum Compute {}

impl Compute {
    pub fn new(install: std::sync::Arc<Install>, _: &std::path::Path, _: Permission) -> Self {
        match *install {}
    }

    pub fn unattended(self) -> Self {
        self
    }

    pub fn beside(&self, _: &'static str, _: Vec<String>) -> std::sync::Arc<Self> {
        match *self {}
    }

    pub fn kept_file(&self, _: &str) -> Option<KeptFile> {
        match *self {}
    }

    pub fn checks_cited(&self, _: &str, _: &str) -> Vec<Accepted> {
        match *self {}
    }

    pub fn made_in(&self, _: &str) -> (Vec<(String, String)>, Vec<Accepted>) {
        match *self {}
    }

    pub fn permission(&self) -> Permission {
        match *self {}
    }

    pub fn allow(&self, _: Permission) {
        match *self {}
    }

    pub fn forget(&self) {
        match *self {}
    }

    pub fn shorten(&self, _: Option<Instant>) {
        match *self {}
    }

    pub fn trouble(&self) -> Option<&'static str> {
        match *self {}
    }

    pub fn take_waiting(&self) -> Option<Waiting> {
        match *self {}
    }

    pub fn decide(&self, _: Waiting, _: bool) {
        match *self {}
    }

    pub fn make_way(&self) -> Option<bool> {
        match *self {}
    }

    pub fn on_begin(&self, _: Option<std::sync::Arc<dyn Fn(Step) + Send + Sync>>) {
        match *self {}
    }

    pub fn last(&self) -> Option<Shown> {
        match *self {}
    }

    pub fn clear(&self) {
        match *self {}
    }

    pub fn use_lean(&self, _: bool) {
        match *self {}
    }

    pub fn wants_lean(&self) -> bool {
        match *self {}
    }

    pub fn has_lean(&self) -> bool {
        match *self {}
    }

    pub fn missing_lean(&self) -> Option<String> {
        match *self {}
    }

    pub fn about_lean(&self) -> String {
        match *self {}
    }
}

impl Tools for Compute {
    fn tools(&self) -> Vec<Tool> {
        match *self {}
    }

    fn permit(&self, _: &Ask<'_>) -> Permit {
        match *self {}
    }

    fn knows(&self, _: &str) -> bool {
        match *self {}
    }

    fn has_effects(&self, _: &str) -> bool {
        match *self {}
    }

    fn carry_out(&self, _: &Ask<'_>, _: &Control) -> Done {
        match *self {}
    }
}
