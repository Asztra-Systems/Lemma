//! There is no isolation for programs on this system yet, so nothing runs, and nothing in here can ever be made.

use std::time::Instant;

use super::{Accepted, Allowed, Ceiling, KeptFile, Shown, Step, Waiting};
use crate::engine::{Ask, Control, Done, Permit, Tool, Tools};
use crate::files::Desk;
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

    pub fn hosted(install: std::sync::Arc<Install>, _: &std::path::Path, _: &str) -> Self {
        match *install {}
    }

    pub fn bind(&self, _: Permission, _: Ceiling, _: bool, _: Allowed) {
        match *self {}
    }

    pub fn rebind(&self, _: Permission, _: Ceiling, _: bool, _: Allowed) {
        match *self {}
    }

    pub fn solves(&self) -> bool {
        match *self {}
    }

    pub fn proves(&self) -> bool {
        match *self {}
    }

    pub fn unattended(self) -> Self {
        self
    }

    pub fn drawing(self) -> Self {
        self
    }

    pub fn follow(&self, _: &str) {
        match *self {}
    }

    pub fn beside(&self, _: &'static str, _: Vec<String>) -> std::sync::Arc<Self> {
        match *self {}
    }

    /// Whether anything can run here right now.
    pub fn runs(&self) -> bool {
        match *self {}
    }

    pub fn keep_file(&self, _: &std::path::Path, _: &str, _: &Control) -> Result<(String, String, u64), String> {
        match *self {}
    }

    pub fn open_kept(&self, _: &str, _: &Control) -> Result<std::fs::File, String> {
        match *self {}
    }

    pub fn permit_file(&self, _: &Ask<'_>, _: &Desk) -> Permit {
        match *self {}
    }

    pub fn carry_file(&self, _: &Ask<'_>, _: &Control, _: &Desk) -> Done {
        match *self {}
    }

    pub fn settle_file(&self, _: &Ask<'_>, _: &Control, _: &Desk) -> Done {
        match *self {}
    }

    pub fn ask_file(&self, _: &Ask<'_>, _: &Desk) -> Option<String> {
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

    pub fn ceiling(&self) -> Ceiling {
        match *self {}
    }

    pub fn set_ceiling(&self, _: Ceiling) {
        match *self {}
    }

    pub fn has_memory(&self, _: u64) -> bool {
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
