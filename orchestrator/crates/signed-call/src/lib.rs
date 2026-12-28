//! Checks a call to a task (`docs/api/tasks-v1.md`, ADR 0151).
//!
//! A person uploads the public half of a key pair ([`read_public_key`]) and keeps the private half in a program of theirs.
//! The program signs each request as RFC 9421 says, and [`verify`] checks it before anything is started. No API key and no
//! shared secret takes part.
//!
//! This crate is **pure**: no I/O and no clock.

mod http;
mod key;
mod parse;

pub use http::{CallError, Incoming, MAX_AGE_SECS, MAX_AHEAD_SECS, verify};
pub use key::{KeyError, MAX_PEM_BYTES, public_key_pem, read_public_key};
