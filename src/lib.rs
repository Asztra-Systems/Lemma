//! Lemma's internal library. The `lemma` executable and its tests are the only intended users.

pub mod cancel;
pub mod chat;
#[cfg(feature = "chatgpt")]
pub mod chatgpt;
pub mod cli;
pub mod connect;
#[cfg(feature = "demo")]
pub mod demo;
pub mod engine;
pub mod http;
pub mod once;
pub mod openai;
pub mod os;
pub mod screen;
pub mod settings;
pub mod sse;
pub mod stdio;
pub mod turn;
pub mod vault;
