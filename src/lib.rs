//! Lemma's internal library. The `lemma` executable and its tests are the only intended users.

pub mod anthropic;
pub mod attempt;
pub mod cancel;
pub mod chat;
#[cfg(feature = "chatgpt")]
pub mod chatgpt;
pub mod cli;
pub mod compute;
pub mod connect;
pub mod context;
#[cfg(feature = "demo")]
pub mod demo;
pub mod engine;
pub mod history;
pub mod http;
pub mod key;
mod live;
pub mod once;
pub mod openai;
pub mod os;
pub mod price;
pub mod provider;
pub mod record;
pub mod records;
pub mod report;
pub mod screen;
pub mod settings;
pub mod shelf;
pub mod sse;
pub mod stdio;
pub mod store;
pub mod tools;
pub mod turn;
pub mod vault;
pub mod web;
pub mod workspace;
